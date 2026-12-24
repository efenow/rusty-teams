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
    /// Turned in after the due date.
    TurnedInLate,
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
        SubmissionStatus::Submitted => {
            let dates = item.assignment.due_at.zip(submission.submitted_at);
            let label = match dates {
                Some((due, submitted)) if submitted > due => WorkLabel::TurnedInLate,
                _ => WorkLabel::TurnedIn,
            };
            WorkState {
                can_undo: open,
                ..state(label, WorkTab::Completed)
            }
        }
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

/// Files of the student that the server does not list as turned in. Read from the submission
/// each time, so the warning outlives a restart.
pub fn missing_files(submission: &Submission) -> Vec<String> {
    if submission.status != SubmissionStatus::Submitted {
        return Vec::new();
    }
    let mut held: Vec<&str> = submission
        .submitted_resources
        .iter()
        .map(|resource| resource.name.as_str())
        .collect();
    let mut is_held = |name: &str| {
        let index = held.iter().position(|other| *other == name);
        index.map(|index| held.swap_remove(index)).is_some()
    };
    submission
        .resources
        .iter()
        .filter(|resource| !is_held(&resource.name))
        .map(|resource| resource.name.clone())
        .collect()
}

/// As in Teams, every tab goes by due date: next first in Upcoming, newest first in the others.
/// Work without a date comes last.
pub fn sort_tab(tab: WorkTab, items: &mut [&WorkItem]) {
    items.sort_by(|left, right| {
        let due = |item: &WorkItem| item.assignment.due_at;
        let by_name = || left.assignment.title.cmp(&right.assignment.title);
        match tab {
            WorkTab::Upcoming => (due(left).is_none(), due(left))
                .cmp(&(due(right).is_none(), due(right)))
                .then_with(by_name),
            WorkTab::PastDue | WorkTab::Completed => due(right).cmp(&due(left)).then_with(by_name),
        }
    });
}
