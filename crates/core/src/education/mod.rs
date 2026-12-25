//! Class work of a student: reading it, adding files, turning it in and undoing that.
//!
//! The rule behind every write here: the server's submission, read again after the write, is the
//! only proof of what happened. An accepted request is not one, and neither is a timeout.

mod problem;
mod rules;

use std::time::Duration;

use chatsvc::education::Education;
pub use chatsvc::education::{
    Assignment, AssignmentStatus, EduClass, EduResource, NewResource, ResourceKind, Submission,
    SubmissionPath, SubmissionStatus,
};
use chrono::{DateTime, Utc};
use graph::{DriveFolder, Graph, UploadDestination, UploadedFile};
use serde::{Deserialize, Serialize};

pub use problem::WorkProblem;
use problem::may_have_been_done;
pub use rules::{TurnInKind, WorkLabel, WorkState, WorkTab, missing_files, sort_tab, work_state};

use crate::error::Result;

/// Teams' documented limit of resources on one submission.
pub const MAX_WORK_RESOURCES: usize = 10;
/// The service can answer with the old state for a moment after it accepted a change.
#[cfg(not(test))]
const CHECK_PAUSES: [Duration; 4] = [
    Duration::ZERO,
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];
#[cfg(test)]
const CHECK_PAUSES: [Duration; 4] = [Duration::ZERO; 4];

#[allow(async_fn_in_trait)]
pub trait WorkRemote {
    async fn classes(&self) -> Result<Vec<EduClass>>;
    async fn assignments(&self, class_id: &str) -> Result<Vec<Assignment>>;
    async fn assignment(&self, class_id: &str, assignment_id: &str) -> Result<Assignment>;
    async fn submissions(
        &self,
        class_id: &str,
        assignment_ids: &[String],
    ) -> Result<Vec<Result<Vec<Submission>>>>;
    async fn submission(&self, path: &SubmissionPath) -> Result<Submission>;
    async fn set_up_folder(&self, path: &SubmissionPath) -> Result<String>;
    async fn upload(
        &self,
        folder: DriveFolder,
        name: &str,
        bytes: &[u8],
        progress: &(dyn Fn(u8) + Send + Sync),
    ) -> Result<UploadedFile>;
    async fn delete_upload(&self, file: &UploadedFile) -> Result<()>;
    async fn add_resource(&self, path: &SubmissionPath, resource: &NewResource) -> Result<()>;
    async fn remove_resource(&self, path: &SubmissionPath, resource_id: &str) -> Result<()>;
    async fn submit(&self, path: &SubmissionPath) -> Result<()>;
    async fn unsubmit(&self, path: &SubmissionPath) -> Result<()>;
}

impl WorkRemote for Graph {
    async fn classes(&self) -> Result<Vec<EduClass>> {
        let mut classes = Education::new(self.session()).classes().await?;
        if classes.iter().any(|class| class.name.is_empty()) {
            match self.joined_teams().await {
                Ok(teams) => name_classes(&mut classes, &teams),
                Err(error) => log::warn!(
                    "education: class names not read: {}",
                    status_of(&error.into())
                ),
            }
        }
        Ok(classes)
    }

    async fn assignments(&self, class_id: &str) -> Result<Vec<Assignment>> {
        Ok(Education::new(self.session()).assignments(class_id).await?)
    }

    async fn assignment(&self, class_id: &str, assignment_id: &str) -> Result<Assignment> {
        let client = Education::new(self.session());
        Ok(client.assignment(class_id, assignment_id).await?)
    }

    async fn submissions(
        &self,
        class_id: &str,
        assignment_ids: &[String],
    ) -> Result<Vec<Result<Vec<Submission>>>> {
        let client = Education::new(self.session());
        let read = client.submissions(class_id, assignment_ids).await?;
        Ok(read.into_iter().map(|list| Ok(list?)).collect())
    }

    async fn submission(&self, path: &SubmissionPath) -> Result<Submission> {
        Ok(Education::new(self.session()).submission(path).await?)
    }

    async fn set_up_folder(&self, path: &SubmissionPath) -> Result<String> {
        Ok(Education::new(self.session()).set_up_folder(path).await?)
    }

    async fn upload(
        &self,
        folder: DriveFolder,
        name: &str,
        bytes: &[u8],
        progress: &(dyn Fn(u8) + Send + Sync),
    ) -> Result<UploadedFile> {
        let destination = UploadDestination::Folder(folder);
        Ok(self
            .upload_file(&destination, name, bytes, progress)
            .await?)
    }

    async fn delete_upload(&self, file: &UploadedFile) -> Result<()> {
        Ok(self
            .delete_uploaded(&file.drive_id, &file.item_id, &file.etag)
            .await?)
    }

    async fn add_resource(&self, path: &SubmissionPath, resource: &NewResource) -> Result<()> {
        let client = Education::new(self.session());
        Ok(client.add_resource(path, resource).await?)
    }

    async fn remove_resource(&self, path: &SubmissionPath, resource_id: &str) -> Result<()> {
        let client = Education::new(self.session());
        Ok(client.remove_resource(path, resource_id).await?)
    }

    async fn submit(&self, path: &SubmissionPath) -> Result<()> {
        Ok(Education::new(self.session()).submit(path).await?)
    }

    async fn unsubmit(&self, path: &SubmissionPath) -> Result<()> {
        Ok(Education::new(self.session()).unsubmit(path).await?)
    }
}

/// One assignment with the student's own submission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkItem {
    pub assignment: Assignment,
    /// `None` when it could not be read. The list then shows no state instead of a wrong one.
    pub submission: Option<Submission>,
}

impl WorkItem {
    pub fn path(&self) -> Option<SubmissionPath> {
        Some(SubmissionPath {
            class_id: self.assignment.class_id.clone(),
            assignment_id: self.assignment.id.clone(),
            submission_id: self.submission.as_ref()?.id.clone(),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClassWork {
    pub classes: Vec<EduClass>,
    pub items: Vec<WorkItem>,
    /// Classes whose assignments could not be read.
    pub unread_classes: Vec<String>,
    pub loaded_at: Option<DateTime<Utc>>,
}

/// The service leaves out the names of its classes. A class is a team with the same id.
fn name_classes(classes: &mut [EduClass], teams: &[graph::Team]) {
    for class in classes.iter_mut().filter(|class| class.name.is_empty()) {
        if let Some(team) = teams
            .iter()
            .find(|team| team.id.eq_ignore_ascii_case(&class.id))
        {
            class.name = team.display_name.clone();
        }
    }
}

/// The submission of `me` among those the account may see. An owner of a class sees everybody's:
/// somebody else's must never show, or be changed, as the own one. A group submission names no
/// student. shortcut: an owner of a class with exactly one group submission sees that one as the
/// own, until the members of a group are read.
fn own_submission(submissions: Vec<Submission>, me: &str) -> Option<Submission> {
    let alone = submissions.len() == 1;
    submissions
        .into_iter()
        .find(|submission| match &submission.owner_id {
            Some(owner) => owner.eq_ignore_ascii_case(me),
            None => alone,
        })
}

/// Reads the assignments of every class. `me` is the user id of the signed-in student.
pub async fn load_class_work<R: WorkRemote>(
    remote: &R,
    me: &str,
    now: DateTime<Utc>,
) -> Result<ClassWork> {
    let classes = remote.classes().await?;
    let mut work = ClassWork {
        loaded_at: Some(now),
        ..ClassWork::default()
    };
    for class in &classes {
        let assignments = match remote.assignments(&class.id).await {
            Ok(assignments) => assignments,
            Err(error) => {
                log::warn!(
                    "education: assignments of a class not read: {}",
                    status_of(&error)
                );
                work.unread_classes.push(class.id.clone());
                continue;
            }
        };
        let shown: Vec<Assignment> = assignments
            .into_iter()
            .filter(|assignment| assignment.status == AssignmentStatus::Assigned)
            .collect();
        let ids: Vec<String> = shown.iter().map(|item| item.id.clone()).collect();
        let submissions = if ids.is_empty() {
            Vec::new()
        } else {
            remote
                .submissions(&class.id, &ids)
                .await
                .unwrap_or_default()
        };
        let mut submissions = submissions.into_iter();
        for assignment in shown {
            let submission = submissions
                .next()
                .and_then(Result::ok)
                .and_then(|list| own_submission(list, me));
            work.items.push(WorkItem {
                assignment,
                submission,
            });
        }
    }
    work.classes = classes;
    Ok(work)
}

/// The assignment with its files, and the submission as the server has it now.
pub async fn load_work_item<R: WorkRemote>(
    remote: &R,
    me: &str,
    class_id: &str,
    assignment_id: &str,
) -> std::result::Result<WorkItem, WorkProblem> {
    let assignment = remote
        .assignment(class_id, assignment_id)
        .await
        .map_err(|error| WorkProblem::of(&error))?;
    let ids = [assignment_id.to_owned()];
    let submissions = remote
        .submissions(class_id, &ids)
        .await
        .and_then(|mut read| read.pop().unwrap_or_else(|| Ok(Vec::new())))
        .map_err(|error| WorkProblem::of(&error))?;
    Ok(WorkItem {
        assignment,
        submission: own_submission(submissions, me),
    })
}

fn status_of(error: &crate::error::Error) -> String {
    match problem::http_status(error) {
        Some(status) => format!("HTTP {status}"),
        None => "no answer".into(),
    }
}

fn numbered(name: &str, taken: &[EduResource]) -> String {
    let free = |candidate: &str| {
        !taken
            .iter()
            .any(|resource| resource.name.eq_ignore_ascii_case(candidate))
    };
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    std::iter::once(name.to_owned())
        .chain((1..).map(|number| format!("{stem} {number}{extension}")))
        .find(|candidate| free(candidate))
        .expect("the numbers do not end")
}

fn accepts_changes(submission: &Submission) -> std::result::Result<(), WorkProblem> {
    match submission.status {
        SubmissionStatus::Working | SubmissionStatus::Reassigned | SubmissionStatus::Returned => {
            Ok(())
        }
        SubmissionStatus::Submitted => Err(WorkProblem::AlreadyTurnedIn),
        SubmissionStatus::Excused | SubmissionStatus::Unknown => Err(WorkProblem::Changed),
    }
}

async fn read<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
) -> std::result::Result<Submission, WorkProblem> {
    remote
        .submission(path)
        .await
        .map_err(|error| WorkProblem::of(&error))
}

/// Reads the submission until `done` holds, and returns it as the last read gave it. `None` when
/// the last read failed: an earlier one may be out of date by then.
async fn check<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    done: impl Fn(&Submission) -> bool,
) -> Option<Submission> {
    let mut last = None;
    for pause in CHECK_PAUSES {
        tokio::time::sleep(pause).await;
        last = remote.submission(path).await.ok();
        if last.as_ref().is_some_and(&done) {
            break;
        }
    }
    last
}

struct NotAttached {
    problem: WorkProblem,
    /// The server refused it, and the submission read afterwards does not hold it.
    certain: bool,
}

/// Attaches `resource`, and trusts only the submission read afterwards.
async fn attach<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    resource: &NewResource,
    is_new: impl Fn(&Submission) -> bool,
) -> std::result::Result<Submission, NotAttached> {
    let sent = remote.add_resource(path, resource).await;
    match (check(remote, path, &is_new).await, sent) {
        (Some(submission), _) if is_new(&submission) => Ok(submission),
        (Some(_), Err(error)) => Err(NotAttached {
            // The submission was just read: neither the assignment nor the work is what is gone.
            problem: match WorkProblem::of(&error) {
                WorkProblem::Deleted | WorkProblem::Changed => WorkProblem::NotAttached,
                problem => problem,
            },
            certain: !may_have_been_done(&error),
        }),
        (Some(_), Ok(())) => Err(NotAttached {
            problem: WorkProblem::NotAttached,
            certain: false,
        }),
        (None, _) => Err(NotAttached {
            problem: WorkProblem::Unclear,
            certain: false,
        }),
    }
}

fn may_grow(submission: &Submission) -> std::result::Result<(), WorkProblem> {
    accepts_changes(submission)?;
    if submission.resources.len() >= MAX_WORK_RESOURCES {
        return Err(WorkProblem::TooManyFiles);
    }
    Ok(())
}

fn holds_file(submission: &Submission, item_id: &str) -> bool {
    submission.resources.iter().any(|resource| {
        resource
            .file_url
            .as_deref()
            .and_then(DriveFolder::from_item_url)
            .is_some_and(|item| item.item_id == item_id)
    })
}

/// Why a file is not part of a submission.
#[derive(Debug, Clone, PartialEq)]
pub struct FileNotAdded {
    pub problem: WorkProblem,
    /// The file is in the drive, only attaching it did not work out. The next try goes on from
    /// here: uploading again could attach it twice.
    pub uploaded: Option<UploadedFile>,
}

impl From<WorkProblem> for FileNotAdded {
    fn from(problem: WorkProblem) -> Self {
        FileNotAdded {
            problem,
            uploaded: None,
        }
    }
}

/// Uploads a file into the submission's folder and attaches it. `uploaded` is what an earlier
/// try left in the drive.
pub async fn add_work_file<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    name: &str,
    bytes: &[u8],
    uploaded: Option<UploadedFile>,
    progress: &(dyn Fn(u8) + Send + Sync),
) -> std::result::Result<Submission, FileNotAdded> {
    let ready = read(remote, path).await.and_then(|current| {
        let held = uploaded
            .as_ref()
            .is_some_and(|file| holds_file(&current, &file.item_id));
        if !held {
            may_grow(&current)?;
        }
        Ok((current, held))
    });
    let current = match ready {
        Ok((current, true)) => return Ok(current),
        Ok((current, false)) => current,
        Err(problem) => return Err(FileNotAdded { problem, uploaded }),
    };
    let uploaded = match uploaded {
        Some(uploaded) => uploaded,
        None => upload_work(remote, path, &current, name, bytes, progress).await?,
    };
    let resource = NewResource::File {
        name: uploaded.name.clone(),
        file_url: uploaded.item_url(),
    };
    let is_new = |submission: &Submission| holds_file(submission, &uploaded.item_id);
    let failure = match attach(remote, path, &resource, is_new).await {
        Ok(submission) => return Ok(submission),
        Err(failure) => failure,
    };
    if !failure.certain {
        return Err(FileNotAdded {
            problem: failure.problem,
            uploaded: Some(uploaded),
        });
    }
    if remote.delete_upload(&uploaded).await.is_err() {
        log::warn!("education: an upload that was not attached stays in the folder");
    }
    Err(failure.problem.into())
}

/// Gives up on a file that is in the drive and whose place in the submission is open. Returns
/// the submission when it holds the file after all.
pub async fn discard_upload<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    file: &UploadedFile,
) -> std::result::Result<Option<Submission>, WorkProblem> {
    let current = read(remote, path).await?;
    if holds_file(&current, &file.item_id) {
        return Ok(Some(current));
    }
    // It is no part of the work either way, so a file that stays must not block the turn-in.
    if remote.delete_upload(file).await.is_err() {
        log::warn!("education: an upload that was not attached stays in the folder");
    }
    Ok(None)
}

async fn upload_work<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    submission: &Submission,
    name: &str,
    bytes: &[u8],
    progress: &(dyn Fn(u8) + Send + Sync),
) -> std::result::Result<UploadedFile, WorkProblem> {
    let folder_url = match submission.resources_folder_url.clone() {
        Some(url) => url,
        None => remote
            .set_up_folder(path)
            .await
            .map_err(|error| WorkProblem::of(&error))?,
    };
    let folder = DriveFolder::from_item_url(&folder_url).ok_or(WorkProblem::NoFolder)?;
    let name = numbered(name, &submission.resources);
    remote
        .upload(folder, &name, bytes, progress)
        .await
        .map_err(|error| match WorkProblem::of(&error) {
            // The assignment was read a moment ago: this is the drive's upload session, or a
            // name taken since it was looked up.
            WorkProblem::Deleted | WorkProblem::Changed | WorkProblem::Refused(_) => {
                WorkProblem::UploadFailed
            }
            problem => problem,
        })
}

pub async fn add_work_link<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    name: &str,
    url: &str,
) -> std::result::Result<Submission, WorkProblem> {
    let before = read(remote, path).await?;
    let holds_link = |resource: &EduResource| resource.link.as_deref() == Some(url);
    if before.resources.iter().any(holds_link) {
        // An earlier try whose answer got lost.
        return Ok(before);
    }
    may_grow(&before)?;
    let resource = NewResource::Link {
        name: name.to_owned(),
        url: url.to_owned(),
    };
    attach(remote, path, &resource, |after| {
        has_new_link(&before, after)
    })
    .await
    .map_err(|error| error.problem)
}

/// Not by count: an upload or a removal may run at the same time.
fn has_new_link(before: &Submission, after: &Submission) -> bool {
    after.resources.iter().any(|resource| {
        resource.kind == ResourceKind::Link
            && !before.resources.iter().any(|old| old.id == resource.id)
    })
}

pub async fn remove_work<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    resource_id: &str,
) -> std::result::Result<Submission, WorkProblem> {
    let gone = |submission: &Submission| {
        !submission
            .resources
            .iter()
            .any(|resource| resource.id == resource_id)
    };
    let sent = remote.remove_resource(path, resource_id).await;
    match (check(remote, path, gone).await, sent) {
        (Some(after), _) if gone(&after) => Ok(after),
        (Some(_), Err(error)) => Err(WorkProblem::of(&error)),
        (Some(_), Ok(())) => Err(WorkProblem::NotRemoved),
        (None, _) => Err(WorkProblem::Unclear),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TurnInResult {
    /// The server's submission reads as turned in. [`missing_files`] tells whether it holds
    /// everything.
    TurnedIn(Submission),
    /// The server refused it, or nothing was sent.
    NotTurnedIn {
        problem: WorkProblem,
        submission: Option<Submission>,
    },
    /// The request went out and may still be carried out.
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UndoResult {
    Undone(Submission),
    /// The server refused it, or nothing was sent.
    NotUndone {
        problem: WorkProblem,
        submission: Option<Submission>,
    },
    /// The request went out and may still be carried out.
    Unknown,
}

fn same_resources(shown: &[EduResource], held: &[EduResource]) -> bool {
    shown.len() == held.len()
        && shown
            .iter()
            .all(|resource| held.iter().any(|other| other.id == resource.id))
}

/// Turns the work in once. `shown` are the files on the student's screen: when the server
/// holds others, nothing is sent and the student looks again.
pub async fn turn_in<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    shown: &[EduResource],
) -> TurnInResult {
    let refused = |problem, submission| TurnInResult::NotTurnedIn {
        problem,
        submission,
    };
    let assignment = match remote.assignment(&path.class_id, &path.assignment_id).await {
        Ok(assignment) => assignment,
        Err(error) => return refused(WorkProblem::of(&error), None),
    };
    let before = match read(remote, path).await {
        Ok(submission) => submission,
        Err(problem) => return refused(problem, None),
    };
    if before.status == SubmissionStatus::Submitted {
        // Turned in from another device, or by an earlier try whose answer got lost.
        return TurnInResult::TurnedIn(before);
    }
    if assignment.status != AssignmentStatus::Assigned {
        return refused(WorkProblem::Closed, Some(before));
    }
    if let Err(problem) = accepts_changes(&before) {
        return refused(problem, Some(before));
    }
    if !same_resources(shown, &before.resources) {
        return refused(WorkProblem::Changed, Some(before));
    }
    let sent = remote.submit(path).await;
    if let Err(error) = &sent
        && problem::not_sent(error)
    {
        return refused(WorkProblem::of(error), Some(before));
    }
    let is_in = |submission: &Submission| submission.status == SubmissionStatus::Submitted;
    // The list of turned in files can follow a moment after the state.
    let is_whole =
        |submission: &Submission| is_in(submission) && missing_files(submission).is_empty();
    match (check(remote, path, is_whole).await, sent) {
        (Some(submission), _) if is_in(&submission) => TurnInResult::TurnedIn(submission),
        (Some(submission), Err(error)) if !may_have_been_done(&error) => {
            refused(WorkProblem::of(&error), Some(submission))
        }
        // Taken, or perhaps taken, and not visible yet.
        _ => TurnInResult::Unknown,
    }
}

pub async fn undo_turn_in<R: WorkRemote>(remote: &R, path: &SubmissionPath) -> UndoResult {
    let refused = |problem, submission| UndoResult::NotUndone {
        problem,
        submission,
    };
    let before = match read(remote, path).await {
        Ok(submission) => submission,
        Err(problem) => return refused(problem, None),
    };
    let is_open = |submission: &Submission| submission.status == SubmissionStatus::Working;
    if is_open(&before) {
        return UndoResult::Undone(before);
    }
    if before.status != SubmissionStatus::Submitted {
        return refused(WorkProblem::Changed, Some(before));
    }
    let sent = remote.unsubmit(path).await;
    // The teacher may have returned it in the same moment.
    let is_open = |submission: &Submission| accepts_changes(submission).is_ok();
    match (check(remote, path, is_open).await, sent) {
        (Some(submission), _) if is_open(&submission) => UndoResult::Undone(submission),
        (Some(submission), Err(error)) if !may_have_been_done(&error) => {
            refused(WorkProblem::of(&error), Some(submission))
        }
        // Taken, or perhaps taken, and not visible yet. "Still turned in" would be a guess the
        // student could rely on.
        _ => UndoResult::Unknown,
    }
}

#[cfg(test)]
mod tests;
