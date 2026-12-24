use std::hash::{Hash as _, Hasher as _};
use std::path::PathBuf;

use chatsvc::education::{EduResource, SubmissionPath};
use chrono::Utc;
use gpui_kit::Context;
use graph::DriveFolder;
use teams_core::education::{self, TurnInResult, UndoResult, WorkProblem};

use super::{
    InDrive, META_STUDENT, META_WORK, Remote, UploadProblem, UploadState, WorkAction, WorkNotice,
    WorkUpload, is_student_licence,
};
use app_base::downloads::{self, DownloadKey};
use teams_core::{FileCard, FileKind, LibraryFile};

use crate::app_state::{AppEvent, AppState};
use crate::channel_files::DownloadSource;
use crate::runtime;

/// Reads a file for an upload, or says why it cannot be used.
pub type ReadFile = fn(&std::path::Path) -> Result<Vec<u8>, String>;

/// The name of an upload among what is being removed.
fn upload_key(upload_id: u64) -> String {
    format!("upload-{upload_id}")
}

fn content_mark(bytes: &[u8]) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Runs a call on the live school service or on the demo's.
macro_rules! on_remote {
    ($remote:expr, |$school:ident| $call:expr) => {
        match $remote {
            Remote::Live(engine) => {
                let $school = engine.remote();
                $call.await
            }
            Remote::Demo(demo) => {
                let $school = &*demo;
                $call.await
            }
        }
    };
}

impl AppState {
    fn school(&self) -> Option<Remote> {
        match &self.education.demo {
            Some(demo) => Some(Remote::Demo(demo.clone())),
            None => self.engine.clone().map(Remote::Live),
        }
    }

    /// The user id that names the own submission.
    fn own_id(&self) -> Option<String> {
        let known = self.directory.me.clone();
        let me = known.or_else(|| crate::data::me(&self.store))?;
        Some(me.user_id)
    }

    /// Reads what the page asked for before there was a connection.
    pub(crate) fn load_wanted_class_work(&mut self, cx: &mut Context<Self>) {
        let ready = self.school().is_some() && self.own_id().is_some();
        if ready && std::mem::take(&mut self.education.wanted) {
            self.refresh_class_work(cx);
            self.reload_open_assignment(cx);
        }
    }

    fn education_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(AppEvent::Education);
        cx.notify();
    }

    fn save_class_work(&self) {
        if self.mode.demo {
            return;
        }
        if let Ok(text) = serde_json::to_string(&self.education.work) {
            let _ = self.store.set_meta(META_WORK, &text);
        }
    }

    /// Asks once per start whether this is a student account. An unanswered question keeps
    /// what the last start knew.
    pub fn detect_education(&mut self, cx: &mut Context<Self>) {
        if self.mode.demo || self.mode.capabilities().personal_chat {
            return;
        }
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let read = runtime::spawn(async move { engine.remote().licence_names().await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(skus)) = read.await else {
                return;
            };
            this.update(cx, |state, cx| {
                let student = skus.iter().any(|sku| is_student_licence(sku));
                if state.education.student == student {
                    return;
                }
                if student {
                    state.education.student = true;
                } else {
                    state.education.clear();
                    let _ = state.store.set_meta(META_WORK, "");
                }
                let value = if student { "true" } else { "false" };
                let _ = state.store.set_meta(META_STUDENT, value);
                state.education_changed(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn refresh_class_work(&mut self, cx: &mut Context<Self>) {
        if self.education.loading || !self.education.student {
            return;
        }
        let Some((school, me)) = self.school().zip(self.own_id()) else {
            // Not "nothing is due", and not a saved list that looks current.
            self.education.wanted = true;
            self.education.load_problem = Some(WorkProblem::Offline);
            return self.education_changed(cx);
        };
        self.education.loading = true;
        self.education_changed(cx);
        let started = self.education.changes;
        let read = runtime::spawn(async move {
            on_remote!(school, |school| education::load_class_work(
                school,
                &me,
                Utc::now()
            ))
            .map_err(|error| WorkProblem::of(&error))
        });
        cx.spawn(async move |this, cx| {
            let read = read.await.unwrap_or(Err(WorkProblem::Offline));
            this.update(cx, |state, cx| {
                state.education.loading = false;
                match read {
                    // Something changed while the list was read: it could show the old state.
                    Ok(_) if state.education.changes != started => {
                        return state.refresh_class_work(cx);
                    }
                    Ok(work) => {
                        state.education.load_problem = None;
                        state.education.put_work(work);
                        state.save_class_work();
                        // Its page says what became of an assignment that left the list.
                        if state.education.open_item().is_none() {
                            state.reload_open_assignment(cx);
                        }
                    }
                    Err(problem) => state.education.load_problem = Some(problem),
                }
                state.education_changed(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn open_assignment(&mut self, class_id: &str, assignment_id: &str, cx: &mut Context<Self>) {
        self.education.open = Some((class_id.to_owned(), assignment_id.to_owned()));
        self.reload_open_assignment(cx);
    }

    /// Opens an assignment from outside its page.
    pub fn show_assignment(&mut self, class_id: &str, assignment_id: &str, cx: &mut Context<Self>) {
        if self.education.student {
            self.open_assignment(class_id, assignment_id, cx);
            cx.emit(AppEvent::ShowAssignments);
        }
    }

    pub fn close_assignment(&mut self, cx: &mut Context<Self>) {
        self.education.open = None;
        self.education_changed(cx);
    }

    /// Reads the open assignment again. It also settles a turn-in whose result was unknown.
    pub fn reload_open_assignment(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.education.open.clone() else {
            return;
        };
        let Some((school, me)) = self.school().zip(self.own_id()) else {
            self.education.wanted = true;
            self.education.open_loading = false;
            self.education.open_problem = Some(WorkProblem::Offline);
            return self.education_changed(cx);
        };
        self.education.open_loading = true;
        self.education.open_problem = None;
        self.education_changed(cx);
        let started = self.education.changes;
        let (class_id, assignment_id) = open.clone();
        let read = runtime::spawn(async move {
            on_remote!(school, |school| education::load_work_item(
                school,
                &me,
                &class_id,
                &assignment_id
            ))
        });
        cx.spawn(async move |this, cx| {
            let read = read.await.unwrap_or(Err(WorkProblem::Offline));
            this.update(cx, |state, cx| {
                let is_open = state.education.open.as_ref() == Some(&open);
                let current = state.education.changes == started;
                if is_open {
                    state.education.open_loading = false;
                }
                match read {
                    Ok(item) if current => {
                        let status = item.submission.as_ref().map(|own| own.status);
                        state.education.put_item(item);
                        state.education.settle_unchecked(&open.1, status);
                        state.save_class_work();
                    }
                    Ok(_) if is_open => return state.reload_open_assignment(cx),
                    Ok(_) => {}
                    Err(problem) if is_open => state.education.open_problem = Some(problem),
                    Err(_) => {}
                }
                state.education_changed(cx);
            })
            .ok();
        })
        .detach();
    }

    fn submission_path(&self, assignment_id: &str) -> Option<SubmissionPath> {
        self.education.item(assignment_id)?.path()
    }

    /// Takes the submission a change ended with.
    fn put_submission(&mut self, assignment_id: &str, submission: education::Submission) {
        if let Some(item) = self.education.item(assignment_id) {
            let mut item = item.clone();
            item.submission = Some(submission);
            self.education.put_item(item);
            self.save_class_work();
        }
    }

    pub fn add_work_files(
        &mut self,
        assignment_id: &str,
        paths: Vec<PathBuf>,
        read: ReadFile,
        cx: &mut Context<Self>,
    ) {
        if self.education.read_only {
            return;
        }
        // Picked while something else ran: the files show as not added, they never just vanish.
        let state = if self.education.may_edit(assignment_id) {
            UploadState::Waiting
        } else {
            UploadState::Failed(UploadProblem::NotNow)
        };
        for path in paths {
            let id = self.education.next_upload;
            self.education.next_upload += 1;
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let progress = self.education.progress_mut(assignment_id);
            progress.uploads.push(WorkUpload {
                id,
                name,
                path,
                state: state.clone(),
                uploaded: None,
            });
        }
        self.run_next_upload(assignment_id, read, cx);
    }

    pub fn retry_work_upload(
        &mut self,
        assignment_id: &str,
        upload_id: u64,
        read: ReadFile,
        cx: &mut Context<Self>,
    ) {
        let may_edit = self.education.may_edit(assignment_id);
        let progress = self.education.progress_mut(assignment_id);
        let failed = progress
            .uploads
            .iter()
            .any(|upload| upload.id == upload_id && matches!(upload.state, UploadState::Failed(_)));
        if !may_edit || !failed || progress.removing.contains(&upload_key(upload_id)) {
            return;
        }
        self.set_upload(assignment_id, upload_id, UploadState::Waiting);
        self.run_next_upload(assignment_id, read, cx);
    }

    /// Takes a failed file off the list. A running one stays until it ends.
    pub fn drop_work_upload(
        &mut self,
        assignment_id: &str,
        upload_id: u64,
        cx: &mut Context<Self>,
    ) {
        let target = self.school().zip(self.submission_path(assignment_id));
        let progress = self.education.progress_mut(assignment_id);
        let Some(upload) = progress.uploads.iter().find(|upload| {
            upload.id == upload_id && matches!(upload.state, UploadState::Failed(_))
        }) else {
            return;
        };
        let Some((in_drive, (school, path))) = upload.uploaded.clone().zip(target) else {
            progress.uploads.retain(|upload| upload.id != upload_id);
            return self.education_changed(cx);
        };
        // The file is in the class folder, and may even be part of the work by now.
        if !progress.removing.insert(upload_key(upload_id)) {
            return;
        }
        progress.notice = None;
        self.education_changed(cx);
        let done = runtime::spawn(async move {
            on_remote!(school, |school| education::discard_upload(
                school,
                &path,
                &in_drive.file
            ))
        });
        let assignment_id = assignment_id.to_owned();
        cx.spawn(async move |this, cx| {
            let done = done.await.unwrap_or(Err(WorkProblem::Offline));
            this.update(cx, |state, cx| {
                let progress = state.education.progress_mut(&assignment_id);
                progress.removing.remove(&upload_key(upload_id));
                match done {
                    Ok(held) => {
                        progress.uploads.retain(|upload| upload.id != upload_id);
                        if let Some(submission) = held {
                            state.put_submission(&assignment_id, submission);
                        }
                    }
                    Err(problem) => progress.notice = Some(WorkNotice::NotRemoved(problem)),
                }
                state.education_changed(cx);
            })
            .ok();
        })
        .detach();
    }

    fn set_upload(&mut self, assignment_id: &str, upload_id: u64, new: UploadState) {
        let uploads = &mut self.education.progress_mut(assignment_id).uploads;
        if let Some(upload) = uploads.iter_mut().find(|upload| upload.id == upload_id) {
            upload.state = new;
        }
    }

    /// One upload at a time per assignment: two would both set up the folder and could pick
    /// the same free name.
    fn run_next_upload(&mut self, assignment_id: &str, read: ReadFile, cx: &mut Context<Self>) {
        self.education_changed(cx);
        let uploads = &self.education.progress_mut(assignment_id).uploads;
        if uploads
            .iter()
            .any(|upload| matches!(upload.state, UploadState::Running(_)))
        {
            return;
        }
        let waiting = uploads
            .iter()
            .find(|upload| upload.state == UploadState::Waiting);
        let Some(upload) = waiting.cloned() else {
            return;
        };
        let (Some(school), Some(path)) = (self.school(), self.submission_path(assignment_id))
        else {
            let problem = UploadProblem::Work(WorkProblem::Offline);
            self.set_upload(assignment_id, upload.id, UploadState::Failed(problem));
            return self.run_next_upload(assignment_id, read, cx);
        };
        self.set_upload(assignment_id, upload.id, UploadState::Running(0));
        let (percent, mut percents) = tokio::sync::mpsc::unbounded_channel();
        let (file, name, uploaded) = (
            upload.path.clone(),
            upload.name.clone(),
            upload.uploaded.clone(),
        );
        let done = runtime::spawn(async move {
            let bytes = tokio::task::spawn_blocking(move || read(&file))
                .await
                .unwrap_or_else(|error| Err(error.to_string()))
                .map_err(|reason| (UploadProblem::File(reason), uploaded.clone()))?;
            let content = content_mark(&bytes);
            let same = uploaded.filter(|earlier| earlier.content == content);
            let uploaded = same.map(|earlier| earlier.file);
            let progress = move |done| {
                let _ = percent.send(done);
            };
            on_remote!(school, |school| education::add_work_file(
                school, &path, &name, &bytes, uploaded, &progress
            ))
            .map_err(|failure| {
                let uploaded = failure.uploaded.map(|file| InDrive { file, content });
                (UploadProblem::Work(failure.problem), uploaded)
            })
        });
        let assignment_id = assignment_id.to_owned();
        cx.spawn(async move |this, cx| {
            while let Some(percent) = percents.recv().await {
                this.update(cx, |state, cx| {
                    let running = UploadState::Running(percent);
                    state.set_upload(&assignment_id, upload.id, running);
                    state.education_changed(cx);
                })
                .ok();
            }
            let done = done.await.unwrap_or_else(|_| {
                let problem = UploadProblem::Work(WorkProblem::Offline);
                Err((problem, upload.uploaded.clone()))
            });
            this.update(cx, |state, cx| {
                match done {
                    Ok(submission) => {
                        state.put_submission(&assignment_id, submission);
                        let progress = state.education.progress_mut(&assignment_id);
                        progress.uploads.retain(|other| other.id != upload.id);
                    }
                    Err((problem, uploaded)) => {
                        let uploads = &mut state.education.progress_mut(&assignment_id).uploads;
                        if let Some(failed) = uploads.iter_mut().find(|one| one.id == upload.id) {
                            failed.state = UploadState::Failed(problem);
                            failed.uploaded = uploaded;
                        }
                    }
                }
                state.run_next_upload(&assignment_id, read, cx);
            })
            .ok();
        })
        .detach();
    }

    fn start_action(&mut self, assignment_id: &str, action: WorkAction, cx: &mut Context<Self>) {
        // A read that is under way holds the state from before this action.
        self.education.changes += 1;
        let progress = self.education.progress_mut(assignment_id);
        progress.action = Some(action);
        progress.notice = None;
        self.education_changed(cx);
    }

    fn end_action(
        &mut self,
        assignment_id: &str,
        notice: Option<WorkNotice>,
        cx: &mut Context<Self>,
    ) {
        self.education.changes += 1;
        let progress = self.education.progress_mut(assignment_id);
        progress.action = None;
        // Another change may have failed meanwhile: only a new notice replaces its notice.
        if notice.is_some() {
            progress.notice = notice;
        }
        self.education_changed(cx);
    }

    /// False when it did not start, because something else runs.
    pub fn add_work_link(
        &mut self,
        assignment_id: &str,
        name: String,
        url: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let target = self.school().zip(self.submission_path(assignment_id));
        let Some((school, path)) = target.filter(|_| self.education.may_edit(assignment_id)) else {
            return false;
        };
        self.start_action(assignment_id, WorkAction::AddingLink, cx);
        let done = runtime::spawn(async move {
            on_remote!(school, |school| education::add_work_link(
                school, &path, &name, &url
            ))
        });
        let assignment_id = assignment_id.to_owned();
        cx.spawn(async move |this, cx| {
            let done = done.await.unwrap_or(Err(WorkProblem::Offline));
            this.update(cx, |state, cx| {
                let notice = match done {
                    Ok(submission) => {
                        state.put_submission(&assignment_id, submission);
                        None
                    }
                    Err(problem) => Some(WorkNotice::NotAdded(problem)),
                };
                state.end_action(&assignment_id, notice, cx);
            })
            .ok();
        })
        .detach();
        true
    }

    pub fn remove_work(&mut self, assignment_id: &str, resource_id: &str, cx: &mut Context<Self>) {
        let target = self.school().zip(self.submission_path(assignment_id));
        let Some((school, path)) = target.filter(|_| self.education.may_edit(assignment_id)) else {
            return;
        };
        let progress = self.education.progress_mut(assignment_id);
        if !progress.removing.insert(resource_id.to_owned()) {
            return;
        }
        progress.notice = None;
        self.education_changed(cx);
        let resource = resource_id.to_owned();
        let done = runtime::spawn(async move {
            on_remote!(school, |school| education::remove_work(
                school, &path, &resource
            ))
        });
        let (assignment_id, resource_id) = (assignment_id.to_owned(), resource_id.to_owned());
        cx.spawn(async move |this, cx| {
            let done = done.await.unwrap_or(Err(WorkProblem::Offline));
            this.update(cx, |state, cx| {
                let progress = state.education.progress_mut(&assignment_id);
                progress.removing.remove(&resource_id);
                match done {
                    Ok(submission) => state.put_submission(&assignment_id, submission),
                    Err(problem) => progress.notice = Some(WorkNotice::NotRemoved(problem)),
                }
                state.education_changed(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Turns the shown work in. Nothing is queued: without a connection it fails right away.
    pub fn turn_in_work(&mut self, assignment_id: &str, cx: &mut Context<Self>) {
        if self.education.turn_in_block(assignment_id).is_some() {
            return;
        }
        let shown: Vec<EduResource> = self
            .education
            .item(assignment_id)
            .and_then(|item| item.submission.as_ref())
            .map(|submission| submission.resources.clone())
            .unwrap_or_default();
        let Some((school, path)) = self.school().zip(self.submission_path(assignment_id)) else {
            let notice = WorkNotice::NotTurnedIn(WorkProblem::Offline);
            return self.end_action(assignment_id, Some(notice), cx);
        };
        self.start_action(assignment_id, WorkAction::TurningIn, cx);
        let done = runtime::spawn(async move {
            on_remote!(school, |school| async {
                education::turn_in(school, &path, &shown).await
            })
        });
        let assignment_id = assignment_id.to_owned();
        cx.spawn(async move |this, cx| {
            let done = done.await.unwrap_or(TurnInResult::Unknown);
            this.update(cx, |state, cx| {
                let notice = match done {
                    TurnInResult::TurnedIn(submission) => {
                        state.put_submission(&assignment_id, submission);
                        None
                    }
                    TurnInResult::NotTurnedIn {
                        problem,
                        submission,
                    } => {
                        if let Some(submission) = submission {
                            state.put_submission(&assignment_id, submission);
                        }
                        Some(WorkNotice::NotTurnedIn(problem))
                    }
                    TurnInResult::Unknown => Some(WorkNotice::Unchecked(WorkAction::TurningIn)),
                };
                state.end_action(&assignment_id, notice, cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn undo_turn_in(&mut self, assignment_id: &str, cx: &mut Context<Self>) {
        let target = self.school().zip(self.submission_path(assignment_id));
        let Some((school, path)) = target.filter(|_| self.education.may_edit(assignment_id)) else {
            return;
        };
        self.start_action(assignment_id, WorkAction::Undoing, cx);
        let done = runtime::spawn(async move {
            on_remote!(school, |school| async {
                education::undo_turn_in(school, &path).await
            })
        });
        let assignment_id = assignment_id.to_owned();
        cx.spawn(async move |this, cx| {
            let done = done.await.unwrap_or(UndoResult::Unknown);
            this.update(cx, |state, cx| {
                let notice = match done {
                    UndoResult::Undone(submission) => {
                        state.put_submission(&assignment_id, submission);
                        None
                    }
                    UndoResult::NotUndone {
                        problem,
                        submission,
                    } => {
                        if let Some(submission) = submission {
                            state.put_submission(&assignment_id, submission);
                        }
                        Some(WorkNotice::NotUndone(problem))
                    }
                    UndoResult::Unknown => Some(WorkNotice::Unchecked(WorkAction::Undoing)),
                };
                state.end_action(&assignment_id, notice, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Opens a file or link of an assignment in the browser.
    pub fn open_work_resource(&mut self, resource: &EduResource, cx: &mut Context<Self>) {
        if let Some(link) = &resource.link {
            // Like a link in a message, so the student sees which site opens.
            if link.starts_with("https://") || link.starts_with("http://") {
                // Later: the shell opens it with an update of this same state.
                let link = link.clone();
                cx.defer(move |cx| app_ui_kit::render::hooks::open_link(&link, cx));
            }
            return;
        }
        let item = resource
            .file_url
            .as_deref()
            .and_then(DriveFolder::from_item_url);
        let (Some(item), Some(engine)) = (item, self.engine.clone()) else {
            return self.open_work_in_teams(cx);
        };
        let page = runtime::spawn(async move { engine.remote().item_web_url(&item).await });
        cx.spawn(async move |this, cx| {
            let page = page.await;
            this.update(cx, |state, cx| match page {
                Ok(Ok(url)) => crate::external_browser::open_url(cx, &state.store, &url),
                _ => state.raise_notice(
                    app_base::ui_locale::tr("education.file_not_opened"),
                    None,
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    /// Saves a file of an assignment like a file of a chat.
    pub fn download_work_resource(&mut self, resource: &EduResource, cx: &mut Context<Self>) {
        let Some(url) = resource.file_url.clone() else {
            return;
        };
        let Some(item) = DriveFolder::from_item_url(&url) else {
            return;
        };
        let (engine, name, demo) = (self.engine.clone(), resource.name.clone(), self.mode.demo);
        let ask = downloads::load_ask_where(&self.store);
        let directory = if demo {
            downloads::demo_directory()
        } else {
            downloads::downloads_directory()
        };
        let looked_up = runtime::spawn(async move {
            let (drive_id, item_id) = (item.drive_id, item.item_id);
            let mut file = LibraryFile {
                drive_id,
                item_id,
                name,
                size: 0,
                cached_url: None,
            };
            if !demo {
                let found = engine?
                    .remote()
                    .resolve_drive_item(&file.drive_id, &file.item_id)
                    .await
                    .ok()?;
                file.size = found.size;
                file.cached_url = Some(found.download_url);
            }
            Some(file)
        });
        cx.spawn(async move |this, cx| {
            let Some(file) = looked_up.await.ok().flatten() else {
                this.update(cx, |state, cx| {
                    let text = app_base::ui_locale::tr("education.file_not_downloaded");
                    state.raise_notice(text, None, cx)
                })
                .ok();
                return;
            };
            let free = downloads::free_name(&directory, &file.name);
            let mut target = directory.join(&free);
            if ask {
                let picked =
                    this.update(cx, |_, cx| cx.prompt_for_new_path(&directory, Some(&free)));
                let Ok(picked) = picked else {
                    return;
                };
                let Ok(Ok(Some(chosen))) = picked.await else {
                    return;
                };
                target = chosen;
            }
            this.update(cx, |state, cx| {
                let card = FileCard {
                    name: file.name.clone(),
                    kind: FileKind::from_name(&file.name),
                    content_type: None,
                    size: Some(file.size),
                    open_url: url.clone(),
                };
                let key = DownloadKey::new("", &file.item_id, &url);
                let replace = target.exists();
                state.start_download(
                    key,
                    card,
                    DownloadSource::Library(file),
                    target,
                    replace,
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    /// Opens the shown assignment in Teams web, for quizzes and other items only it can show.
    pub fn open_work_in_teams(&mut self, cx: &mut Context<Self>) {
        let item = self.education.open_item();
        if let Some(url) = item.and_then(|item| item.assignment.web_url.clone()) {
            crate::external_browser::open_url(cx, &self.store, &url);
        }
    }
}
