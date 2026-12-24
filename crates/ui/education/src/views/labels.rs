//! The words of the assignment pages.

use app_base::format::{
    WeekdayWidth, Zone, clock_format, day_month_label, decimal_label, long_date_label,
    weekday_date_label, weekday_name,
};
use chrono::{DateTime, Datelike as _, NaiveDate, Utc};
use gpui_kit::Hsla;
use teams_core::FileKind;
use teams_core::education::{
    ResourceKind, Submission, TurnInKind, WorkItem, WorkLabel, WorkProblem, WorkTab, work_state,
};

use crate::education::{TurnInBlock, UploadProblem, WorkAction, WorkNotice};
use crate::i18n::{tr, tr_with};
use crate::theme;

fn clock(time: DateTime<Utc>, zone: Zone) -> String {
    zone.at(time).format(clock_format()).to_string()
}

fn day_in(time: DateTime<Utc>, zone: Zone) -> NaiveDate {
    zone.at(time).date_naive()
}

/// "Wed, 12/23, 2:44 PM"
pub fn moment(time: DateTime<Utc>, zone: Zone) -> String {
    let day = weekday_date_label(day_in(time, zone));
    format!("{day}, {}", clock(time, zone))
}

/// The day an assignment is listed under, and what stands beside the date.
pub fn group_title(
    due: Option<DateTime<Utc>>,
    tab: WorkTab,
    now: DateTime<Utc>,
    zone: Zone,
) -> (String, String) {
    let Some(due) = due else {
        return (tr("education.no_due_date"), String::new());
    };
    let (day, today) = (day_in(due, zone), day_in(now, zone));
    let away = (day - today).num_days();
    let beside = match (tab, away) {
        (WorkTab::PastDue, 0) => tr("education.due_today"),
        (WorkTab::PastDue, -1) => tr("education.due_yesterday"),
        (WorkTab::PastDue, away) => {
            tr_with("education.due_days_ago", &[("count", &(-away).to_string())])
        }
        (_, 0) => tr("education.today"),
        (_, 1) => tr("education.tomorrow"),
        (_, -1) => tr("education.yesterday"),
        _ => weekday_name(day.weekday(), WeekdayWidth::Full),
    };
    let date = if day.year() == today.year() {
        day_month_label(day)
    } else {
        long_date_label(day)
    };
    (date, beside)
}

/// The line under a title in the list. The group above names the due day.
pub fn row_time(item: &WorkItem, tab: WorkTab, zone: Zone) -> Option<String> {
    let due = item.assignment.due_at;
    let submitted = item
        .submission
        .as_ref()
        .and_then(|submission| submission.submitted_at);
    if tab == WorkTab::Completed
        && let Some(submitted) = submitted
    {
        let same_day = due.is_some_and(|due| day_in(due, zone) == day_in(submitted, zone));
        return Some(if same_day {
            tr_with(
                "education.submitted_at",
                &[("time", &clock(submitted, zone))],
            )
        } else {
            tr_with(
                "education.submitted_on",
                &[("time", &moment(submitted, zone))],
            )
        });
    }
    let time = clock(due?, zone);
    Some(tr_with("education.due_at", &[("time", &time)]))
}

/// "Due December 27, 2026, 8:00 PM"
pub fn due_text(item: &WorkItem, zone: Zone) -> String {
    match item.assignment.due_at {
        Some(due) => {
            let time = format!(
                "{}, {}",
                long_date_label(day_in(due, zone)),
                clock(due, zone)
            );
            tr_with("education.due", &[("time", &time)])
        }
        None => tr("education.no_due_date"),
    }
}

/// "Closes ..." only while the teacher still takes work: afterwards the state says it all.
pub fn close_text(item: &WorkItem, now: DateTime<Utc>, zone: Zone) -> Option<String> {
    let closes = item.assignment.closes_at.filter(|closes| *closes > now)?;
    Some(tr_with(
        "education.closes",
        &[("time", &moment(closes, zone))],
    ))
}

/// The state on the page of an assignment.
pub fn status_text(item: &WorkItem, now: DateTime<Utc>, zone: Zone) -> (String, Hsla) {
    let at = |key: &str, time: fn(&Submission) -> Option<DateTime<Utc>>| match item
        .submission
        .as_ref()
        .and_then(time)
    {
        Some(time) => format!("{} · {}", tr(key), moment(time, zone)),
        None => tr(key),
    };
    let submitted = |submission: &Submission| submission.submitted_at;
    let returned = |submission: &Submission| submission.returned_at;
    match work_state(item, now).label {
        WorkLabel::Open => (tr("education.not_turned_in"), theme::text_soft()),
        WorkLabel::PastDue | WorkLabel::NotTurnedIn => {
            (tr("education.not_turned_in"), theme::red_soft())
        }
        WorkLabel::TurnedIn => (at("education.turned_in", submitted), theme::green()),
        WorkLabel::TurnedInLate => (at("education.turned_in_late", submitted), theme::green()),
        WorkLabel::Returned => (at("education.returned", returned), theme::green()),
        WorkLabel::ReturnedForRevision => (at("education.for_revision", returned), theme::amber()),
        WorkLabel::Excused => (tr("education.excused"), theme::text_muted()),
        WorkLabel::Unknown => (tr("education.state_unknown"), theme::amber()),
    }
}

/// The mark in the list. Open and overdue work has none: its tab and time say it.
pub fn badge_text(item: &WorkItem, now: DateTime<Utc>) -> Option<(String, Hsla)> {
    let (key, color) = match work_state(item, now).label {
        WorkLabel::Open | WorkLabel::PastDue => return None,
        WorkLabel::NotTurnedIn => ("education.not_turned_in", theme::red_soft()),
        WorkLabel::TurnedIn | WorkLabel::TurnedInLate => ("education.turned_in", theme::green()),
        WorkLabel::Returned => ("education.returned", theme::green()),
        WorkLabel::ReturnedForRevision => ("education.needs_revision", theme::amber()),
        WorkLabel::Excused => ("education.excused", theme::text_muted()),
        WorkLabel::Unknown => ("education.state_unknown", theme::amber()),
    };
    Some((tr(key), color))
}

fn number(value: f64) -> String {
    if value.fract() == 0. {
        format!("{value:.0}")
    } else {
        decimal_label(value, 1)
    }
}

pub fn points_text(item: &WorkItem) -> Option<String> {
    let max = item.assignment.max_points.map(number);
    let points = item
        .submission
        .as_ref()
        .and_then(|submission| submission.points)
        .map(number);
    match (points, max) {
        (Some(points), Some(max)) => Some(tr_with(
            "education.points_of",
            &[("points", &points), ("max", &max)],
        )),
        (Some(points), None) | (None, Some(points)) => {
            Some(tr_with("education.points", &[("points", &points)]))
        }
        (None, None) => None,
    }
}

pub fn tab_text(tab: WorkTab) -> String {
    tr(match tab {
        WorkTab::Upcoming => "education.tab_upcoming",
        WorkTab::PastDue => "education.tab_past_due",
        WorkTab::Completed => "education.tab_completed",
    })
}

pub fn empty_text(tab: WorkTab) -> String {
    tr(match tab {
        WorkTab::Upcoming => "education.empty_upcoming",
        WorkTab::PastDue => "education.empty_past_due",
        WorkTab::Completed => "education.empty_completed",
    })
}

pub fn turn_in_text(kind: TurnInKind, group: bool) -> String {
    tr(match kind {
        TurnInKind::Late => "education.turn_in_late",
        TurnInKind::Again => "education.turn_in_again",
        TurnInKind::First if group => "education.turn_in_group",
        TurnInKind::First => "education.turn_in",
    })
}

pub fn block_text(block: TurnInBlock) -> Option<String> {
    Some(tr(match block {
        TurnInBlock::UploadRunning => "education.block_uploading",
        TurnInBlock::UploadFailed => "education.block_failed",
        TurnInBlock::ReadOnly => "education.block_read_only",
        TurnInBlock::Wait => return None,
    }))
}

pub fn problem_text(problem: &WorkProblem) -> String {
    let key = match problem {
        WorkProblem::Offline => "offline",
        WorkProblem::SignIn => "sign_in",
        WorkProblem::Closed => "closed",
        WorkProblem::Deleted => "deleted",
        WorkProblem::NoAccess => "no_access",
        WorkProblem::Locked => "locked",
        WorkProblem::StorageFull => "storage_full",
        WorkProblem::TooManyFiles => "too_many_files",
        WorkProblem::EmptyFile => "empty_file",
        WorkProblem::AlreadyTurnedIn => "already_turned_in",
        WorkProblem::Changed => "changed",
        WorkProblem::Busy => "busy",
        WorkProblem::NoFolder | WorkProblem::UploadFailed => "upload_failed",
        WorkProblem::NotAttached => "not_attached",
        WorkProblem::NotRemoved => "not_removed",
        WorkProblem::Unclear => "unclear",
        WorkProblem::NotConfirmed => "not_confirmed",
        WorkProblem::Refused(Some(status)) => {
            let code = status.to_string();
            return tr_with("education.problem.refused", &[("code", &code)]);
        }
        WorkProblem::Refused(None) => "refused_plain",
    };
    tr(&format!("education.problem.{key}"))
}

pub fn upload_problem_text(problem: &UploadProblem) -> String {
    match problem {
        UploadProblem::File(reason) => reason.clone(),
        UploadProblem::NotNow => tr("education.upload_not_now"),
        UploadProblem::Work(problem) => problem_text(problem),
    }
}

pub fn notice_text(notice: &WorkNotice) -> String {
    let with_reason =
        |key: &str, problem: &WorkProblem| format!("{} {}", tr(key), problem_text(problem));
    match notice {
        WorkNotice::NotTurnedIn(problem) => with_reason("education.notice_not_turned_in", problem),
        WorkNotice::NotUndone(problem) => with_reason("education.notice_not_undone", problem),
        // "Not added" would be a claim here.
        WorkNotice::NotAdded(WorkProblem::Unclear)
        | WorkNotice::NotRemoved(WorkProblem::Unclear) => problem_text(&WorkProblem::Unclear),
        WorkNotice::NotAdded(problem) => with_reason("education.notice_link_not_added", problem),
        WorkNotice::NotRemoved(problem) => with_reason("education.notice_not_removed", problem),
        WorkNotice::Unchecked(WorkAction::Undoing) => tr("education.notice_undo_unchecked"),
        WorkNotice::Unchecked(_) => tr("education.notice_unchecked"),
    }
}

/// The kind the file badge shows. `None` for links and items of other apps.
pub fn file_kind(kind: ResourceKind, name: &str) -> Option<FileKind> {
    match kind {
        ResourceKind::Link | ResourceKind::App => None,
        ResourceKind::Word => Some(FileKind::Word),
        ResourceKind::Excel => Some(FileKind::Excel),
        ResourceKind::PowerPoint => Some(FileKind::PowerPoint),
        ResourceKind::File | ResourceKind::Media => Some(FileKind::from_name(name)),
    }
}

#[cfg(test)]
mod tests {
    use app_base::ui_locale::apply_locale;
    use chrono::TimeZone as _;
    use teams_core::education::{Assignment, AssignmentStatus, SubmissionStatus};

    use super::*;

    fn item(due: DateTime<Utc>) -> WorkItem {
        WorkItem {
            assignment: Assignment {
                id: "a".into(),
                class_id: "c".into(),
                title: "Essay".into(),
                status: AssignmentStatus::Assigned,
                instructions: None,
                instructions_html: false,
                assigned_at: None,
                due_at: Some(due),
                closes_at: None,
                allows_late: true,
                students_can_add: true,
                max_points: Some(20.),
                web_url: None,
                categories: Vec::new(),
                resources: Vec::new(),
            },
            submission: Some(Submission {
                id: "s".into(),
                owner_id: None,
                status: SubmissionStatus::Working,
                group: false,
                submitted_at: None,
                returned_at: None,
                resources_folder_url: None,
                resources: Vec::new(),
                submitted_resources: Vec::new(),
                feedback: None,
                feedback_html: false,
                points: None,
            }),
        }
    }

    #[test]
    fn due_times_use_the_zone_of_the_user() {
        let _guard = crate::i18n::locale_test_lock();
        apply_locale("en");
        let due = Utc.with_ymd_and_hms(2026, 3, 10, 22, 59, 0).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 3, 10, 8, 0, 0).unwrap();
        let zone = |hours: i32| Zone::Fixed(chrono::FixedOffset::east_opt(hours * 3600).unwrap());
        let beside = |hours| group_title(Some(due), WorkTab::Upcoming, now, zone(hours)).1;
        assert_eq!(beside(1), "Today");
        // Two hours east the same instant is already the next day.
        assert_eq!(beside(2), "Tomorrow");
        assert!(due_text(&item(due), zone(1)).contains("23:59"));
        assert!(due_text(&item(due), zone(2)).contains("00:59"));
    }

    #[test]
    fn past_due_groups_count_the_days() {
        let _guard = crate::i18n::locale_test_lock();
        apply_locale("en");
        let now = Utc.with_ymd_and_hms(2026, 3, 10, 8, 0, 0).unwrap();
        let ago = |days| {
            let due = now - chrono::Duration::days(days);
            group_title(
                Some(due),
                WorkTab::PastDue,
                now,
                Zone::Fixed(chrono::FixedOffset::east_opt(0).unwrap()),
            )
            .1
        };
        assert_eq!(ago(0), "Due today");
        assert_eq!(ago(1), "Due yesterday");
        assert_eq!(ago(22), "Due 22 days ago");
    }

    #[test]
    fn work_handed_in_on_another_day_names_that_day() {
        let _guard = crate::i18n::locale_test_lock();
        apply_locale("en");
        let zone = Zone::Fixed(chrono::FixedOffset::east_opt(0).unwrap());
        let due = Utc.with_ymd_and_hms(2026, 12, 20, 20, 59, 0).unwrap();
        let mut item = item(due);
        item.submission.as_mut().unwrap().submitted_at = Some(due - chrono::Duration::hours(2));
        let row = |item: &WorkItem| row_time(item, WorkTab::Completed, zone).unwrap();
        assert_eq!(row(&item), "Submitted at 18:59");
        item.submission.as_mut().unwrap().submitted_at = Some(due + chrono::Duration::days(3));
        assert!(row(&item).contains("23"), "{}", row(&item));
        assert_eq!(
            row_time(&item, WorkTab::PastDue, zone).unwrap(),
            "Due at 20:59"
        );
    }

    #[test]
    fn points_show_only_what_is_known() {
        let _guard = crate::i18n::locale_test_lock();
        apply_locale("en");
        let mut item = item(Utc::now());
        assert_eq!(points_text(&item).as_deref(), Some("20 points"));
        item.submission.as_mut().unwrap().points = Some(17.5);
        assert_eq!(points_text(&item).as_deref(), Some("17.5 / 20 points"));
        item.assignment.max_points = None;
        item.submission.as_mut().unwrap().points = None;
        assert_eq!(points_text(&item), None);
    }

    #[test]
    fn every_problem_and_notice_has_words() {
        let _guard = crate::i18n::locale_test_lock();
        for locale in ["en", "de"] {
            apply_locale(locale);
            for problem in [
                WorkProblem::Offline,
                WorkProblem::SignIn,
                WorkProblem::Closed,
                WorkProblem::Deleted,
                WorkProblem::NoAccess,
                WorkProblem::Locked,
                WorkProblem::StorageFull,
                WorkProblem::TooManyFiles,
                WorkProblem::EmptyFile,
                WorkProblem::AlreadyTurnedIn,
                WorkProblem::Changed,
                WorkProblem::Busy,
                WorkProblem::NoFolder,
                WorkProblem::UploadFailed,
                WorkProblem::NotAttached,
                WorkProblem::NotRemoved,
                WorkProblem::Unclear,
                WorkProblem::NotConfirmed,
                WorkProblem::Refused(Some(400)),
                WorkProblem::Refused(None),
            ] {
                let texts = [
                    notice_text(&WorkNotice::NotTurnedIn(problem.clone())),
                    notice_text(&WorkNotice::NotUndone(problem.clone())),
                    notice_text(&WorkNotice::NotAdded(problem.clone())),
                    notice_text(&WorkNotice::NotRemoved(problem)),
                ];
                assert!(
                    texts.iter().all(|text| !text.contains("education.")),
                    "{texts:?}"
                );
            }
        }
        apply_locale("en");
    }
}
