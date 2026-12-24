use chatsvc::education::{AssignmentStatus, Submission, SubmissionStatus};
use chrono::{DateTime, Utc};

use super::WorkItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkLabel {
    /// Open work that is not due yet.
    Open,
    PastDue,
    /// Too late: the teacher takes no more work.
    NotTurnedIn,
    TurnedIn,
    Returned,
    ReturnedForRevision,
    Excused,
    /// The submission could not be read.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnInKind {
    First,
    Late,
    Again,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkTab {
    Upcoming,
    PastDue,
    Completed,
}

/// What the student sees and may do. Derived from server data only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkState {
    pub label: WorkLabel,
    pub tab: WorkTab,
    /// Add and remove files and links.
    pub can_edit: bool,
    pub turn_in: Option<TurnInKind>,
    pub can_undo: bool,
}

fn accepts_work(item: &WorkItem, now: DateTime<Utc>) -> bool {
    let assignment = &item.assignment;
    let late = assignment.due_at.is_some_and(|due| now > due);
    assignment.status == AssignmentStatus::Assigned
        && assignment.closes_at.is_none_or(|close| now <= close)
        && (!late || assignment.allows_late)
}

pub fn work_state(item: &WorkItem, now: DateTime<Utc>) -> WorkState {
    let open = accepts_work(item, now);
    let late = item.assignment.due_at.is_some_and(|due| now > due);
    let by_date = if late {
        WorkTab::PastDue
    } else {
        WorkTab::Upcoming
    };
    let state = |label, tab| WorkState {
        label,
        tab,
        can_edit: false,
        turn_in: None,
        can_undo: false,
    };
    let Some(submission) = &item.submission else {
        return state(WorkLabel::Unknown, by_date);
    };
    let editable = |label, tab, kind| WorkState {
        can_edit: open && item.assignment.students_can_add,
        turn_in: open.then_some(kind),
        ..state(label, tab)
    };
    match submission.status {
        SubmissionStatus::Working if !open => state(WorkLabel::NotTurnedIn, WorkTab::PastDue),
        SubmissionStatus::Working if late => {
            editable(WorkLabel::PastDue, by_date, TurnInKind::Late)
        }
        SubmissionStatus::Working => editable(WorkLabel::Open, by_date, TurnInKind::First),
        SubmissionStatus::Submitted => WorkState {
            can_undo: open,
            ..state(WorkLabel::TurnedIn, WorkTab::Completed)
        },
        // Still to do, unless it is too late to do it.
        SubmissionStatus::Reassigned => {
            let tab = if open { by_date } else { WorkTab::Completed };
            editable(WorkLabel::ReturnedForRevision, tab, TurnInKind::Again)
        }
        SubmissionStatus::Returned => {
            editable(WorkLabel::Returned, WorkTab::Completed, TurnInKind::Again)
        }
        SubmissionStatus::Excused => state(WorkLabel::Excused, WorkTab::Completed),
        SubmissionStatus::Unknown => state(WorkLabel::Unknown, by_date),
    }
}

fn finished_at(submission: Option<&Submission>) -> Option<DateTime<Utc>> {
    let submission = submission?;
    submission.returned_at.max(submission.submitted_at)
}

/// Upcoming: next due first, undated last. The other tabs: newest first.
pub fn sort_tab(tab: WorkTab, items: &mut [&WorkItem]) {
    items.sort_by(|left, right| {
        let due = |item: &WorkItem| item.assignment.due_at;
        let by_name = || left.assignment.title.cmp(&right.assignment.title);
        match tab {
            WorkTab::Upcoming => (due(left).is_none(), due(left))
                .cmp(&(due(right).is_none(), due(right)))
                .then_with(by_name),
            WorkTab::PastDue => due(right).cmp(&due(left)).then_with(by_name),
            WorkTab::Completed => finished_at(right.submission.as_ref())
                .cmp(&finished_at(left.submission.as_ref()))
                .then_with(by_name),
        }
    });
}
