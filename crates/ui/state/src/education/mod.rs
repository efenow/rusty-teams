//! Assignments of a student account: which are shown, the uploads and turn-ins that run, and
//! the last read state for offline reading.

mod actions;
mod demo;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use graph::UploadedFile;
use store::Store;
use teams_core::education::{
    ClassWork, SubmissionStatus, WorkItem, WorkProblem, WorkTab, work_state,
};

use crate::backend::Engine;
use demo::DemoSchool;

const META_STUDENT: &str = "education.student";
const META_WORK: &str = "education.class_work";

#[derive(Clone)]
enum Remote {
    Live(Arc<Engine>),
    Demo(Arc<DemoSchool>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadState {
    Waiting,
    Running(u8),
    Failed(UploadProblem),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadProblem {
    /// The file on this device could not be used. The text names the reason.
    File(String),
    /// Another change ran, or the work was turned in, when the file was picked.
    NotNow,
    Work(WorkProblem),
}

/// A file on its way into a submission. It leaves the list once the server holds it, or when
/// the student removes it, never on a failure.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkUpload {
    pub id: u64,
    pub name: String,
    pub path: PathBuf,
    pub state: UploadState,
    /// Set when the file is in the drive and only its place in the submission is open.
    uploaded: Option<InDrive>,
}

#[derive(Debug, Clone, PartialEq)]
struct InDrive {
    file: UploadedFile,
    /// Of the content that was uploaded. A file changed since is uploaded again.
    content: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkAction {
    TurningIn,
    Undoing,
    AddingLink,
}

/// What the last action on an assignment ended with, until the next one starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkNotice {
    NotTurnedIn(WorkProblem),
    /// A turn-in or undo went out and its result could not be read.
    Unchecked(WorkAction),
    NotUndone(WorkProblem),
    NotAdded(WorkProblem),
    NotRemoved(WorkProblem),
}

/// What happens to one assignment on this device. Kept while another page is open.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkProgress {
    pub uploads: Vec<WorkUpload>,
    pub action: Option<WorkAction>,
    pub removing: HashSet<String>,
    pub notice: Option<WorkNotice>,
}

impl WorkProgress {
    fn is_idle(&self) -> bool {
        self.uploads.is_empty() && self.action.is_none() && self.removing.is_empty()
    }

    fn is_unchecked(&self) -> bool {
        matches!(self.notice, Some(WorkNotice::Unchecked(_)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnInBlock {
    UploadRunning,
    UploadFailed,
    /// The app was started read-only.
    ReadOnly,
    /// Another change runs, or the server state is not known yet.
    Wait,
}

pub struct EducationState {
    /// The account is a student of a school organization.
    pub student: bool,
    read_only: bool,
    /// The page asked for data before there was a connection.
    wanted: bool,
    pub work: ClassWork,
    pub loading: bool,
    pub load_problem: Option<WorkProblem>,
    /// The open assignment: class id and assignment id.
    pub open: Option<(String, String)>,
    pub open_loading: bool,
    pub open_problem: Option<WorkProblem>,
    /// Assignments read from the server since the start, so their state is not only a saved one.
    fresh: HashSet<String>,
    progress: HashMap<String, WorkProgress>,
    next_upload: u64,
    /// Counts local changes. A list read that started before one is out of date.
    changes: u64,
    demo: Option<Arc<DemoSchool>>,
}

impl EducationState {
    pub fn load(store: &Store, demo: bool, read_only: bool) -> Self {
        let saved = |key| store.meta(key).ok().flatten();
        let student = demo || saved(META_STUDENT).as_deref() == Some("true");
        let work = saved(META_WORK)
            .filter(|_| student && !demo)
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        EducationState {
            student,
            work,
            demo: demo.then(|| Arc::new(DemoSchool::new(Utc::now()))),
            ..EducationState::empty(read_only)
        }
    }

    fn empty(read_only: bool) -> Self {
        EducationState {
            student: false,
            read_only,
            wanted: false,
            work: ClassWork::default(),
            loading: false,
            load_problem: None,
            open: None,
            open_loading: false,
            open_problem: None,
            fresh: HashSet::new(),
            progress: HashMap::new(),
            next_upload: 0,
            changes: 0,
            demo: None,
        }
    }

    pub fn item(&self, assignment_id: &str) -> Option<&WorkItem> {
        self.work
            .items
            .iter()
            .find(|item| item.assignment.id == assignment_id)
    }

    pub fn open_item(&self) -> Option<&WorkItem> {
        self.item(&self.open.as_ref()?.1)
    }

    pub fn progress(&self, assignment_id: &str) -> Option<&WorkProgress> {
        self.progress.get(assignment_id)
    }

    pub fn class_name(&self, class_id: &str) -> &str {
        self.work
            .classes
            .iter()
            .find(|class| class.id == class_id)
            .map_or("", |class| class.name.as_str())
    }

    /// The assignments of a tab, sorted. `query` matches the title and the class name.
    pub fn tab_items(
        &self,
        tab: WorkTab,
        class_id: Option<&str>,
        query: &str,
        now: DateTime<Utc>,
    ) -> Vec<&WorkItem> {
        let query = query.trim().to_lowercase();
        let mut items: Vec<&WorkItem> = self
            .work
            .items
            .iter()
            .filter(|item| {
                let assignment = &item.assignment;
                work_state(item, now).tab == tab
                    && class_id.is_none_or(|id| id == assignment.class_id)
                    && (assignment.title.to_lowercase().contains(&query)
                        || self
                            .class_name(&assignment.class_id)
                            .to_lowercase()
                            .contains(&query))
            })
            .collect();
        teams_core::education::sort_tab(tab, &mut items);
        items
    }

    /// Why the turn-in button of an assignment that takes work is off.
    pub fn turn_in_block(&self, assignment_id: &str) -> Option<TurnInBlock> {
        if self.read_only {
            return Some(TurnInBlock::ReadOnly);
        }
        let failed = |upload: &WorkUpload| matches!(upload.state, UploadState::Failed(_));
        if let Some(progress) = self.progress.get(assignment_id) {
            if progress.uploads.iter().any(|upload| !failed(upload)) {
                return Some(TurnInBlock::UploadRunning);
            }
            if progress.uploads.iter().any(failed) {
                return Some(TurnInBlock::UploadFailed);
            }
            if !progress.is_idle() || progress.is_unchecked() {
                return Some(TurnInBlock::Wait);
            }
        }
        (!self.fresh.contains(assignment_id)).then_some(TurnInBlock::Wait)
    }

    /// Files and links may change now.
    pub fn may_edit(&self, assignment_id: &str) -> bool {
        !self.read_only
            && self.fresh.contains(assignment_id)
            && self
                .progress
                .get(assignment_id)
                .is_none_or(|progress| progress.action.is_none() && !progress.is_unchecked())
    }

    /// The server answered after a turn-in or undo whose result was unknown. Not done is said
    /// out loud: the warning must not just go away. An answer without a state settles nothing.
    fn settle_unchecked(&mut self, assignment_id: &str, status: Option<SubmissionStatus>) {
        let progress = self.progress_mut(assignment_id);
        let Some(WorkNotice::Unchecked(action)) = progress.notice else {
            return;
        };
        let turned_in = match status {
            None | Some(SubmissionStatus::Unknown) => return,
            Some(status) => status == SubmissionStatus::Submitted,
        };
        progress.notice = match action {
            WorkAction::TurningIn if !turned_in => {
                Some(WorkNotice::NotTurnedIn(WorkProblem::NotConfirmed))
            }
            WorkAction::Undoing if turned_in => {
                Some(WorkNotice::NotUndone(WorkProblem::NotConfirmed))
            }
            _ => None,
        };
    }

    fn progress_mut(&mut self, assignment_id: &str) -> &mut WorkProgress {
        self.progress.entry(assignment_id.to_owned()).or_default()
    }

    fn put_item(&mut self, item: WorkItem) {
        self.changes += 1;
        self.fresh.insert(item.assignment.id.clone());
        let known = self
            .work
            .items
            .iter_mut()
            .find(|known| known.assignment.id == item.assignment.id);
        match known {
            Some(known) => *known = item,
            None => self.work.items.push(item),
        }
    }

    /// Takes a newly read list. Files of an assignment only come with its page, so the ones
    /// known already stay. A submission that could not be read stays empty: the saved one could
    /// say "Turned in" about work that was given back since.
    fn put_work(&mut self, mut work: ClassWork) {
        for item in &mut work.items {
            if let Some(known) = self.item(&item.assignment.id)
                && item.assignment.resources.is_empty()
            {
                item.assignment.resources = known.assignment.resources.clone();
            }
        }
        let unread = |item: &&WorkItem| work.unread_classes.contains(&item.assignment.class_id);
        let kept: Vec<WorkItem> = self
            .work
            .items
            .iter()
            .filter(unread)
            .map(|item| WorkItem {
                submission: None,
                ..item.clone()
            })
            .collect();
        work.items.extend(kept);
        // Gone from the list while something runs on it: the result still needs its place.
        let busy = |item: &&WorkItem| {
            let id = &item.assignment.id;
            self.progress.get(id).is_some_and(|one| !one.is_idle())
                && !work.items.iter().any(|other| other.assignment.id == *id)
        };
        let busy: Vec<WorkItem> = self.work.items.iter().filter(busy).cloned().collect();
        work.items.extend(busy);
        self.work = work;
    }

    /// The account is no student any more: nothing of its class work stays.
    fn clear(&mut self) {
        let demo = self.demo.take();
        *self = EducationState {
            demo,
            next_upload: self.next_upload,
            changes: self.changes + 1,
            ..EducationState::empty(self.read_only)
        };
    }
}

/// Student licences are the only sign of a school account that Teams web's token can read
/// with one request. Names look like `M365EDU_A3_STUUSEBNFT` and `STANDARDWOFFPACK_STUDENT`.
fn is_student_licence(sku: &str) -> bool {
    let sku = sku.to_ascii_uppercase();
    sku.contains("STUDENT") || sku.contains("STUUSEBNFT")
}

#[cfg(test)]
mod tests;
