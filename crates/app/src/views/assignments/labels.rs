//! The words of the assignment pages.

use app_base::format::{Zone, clock_format, decimal_label, weekday_date_label};
use chrono::{DateTime, Utc};
use gpui_kit::Hsla;
use teams_core::education::{
    ResourceKind, Submission, TurnInKind, WorkItem, WorkLabel, WorkProblem, WorkTab, work_state,
};

use crate::education::{TurnInBlock, UploadProblem, WorkAction, WorkNotice};
use crate::i18n::{tr, tr_with};
use crate::theme;

fn moment(time: DateTime<Utc>, now: DateTime<Utc>, zone: Zone) -> String {
    let (local, today) = (zone.at(time), zone.at(now).date_naive());
    let day = match (local.date_naive() - today).num_days() {
        0 => tr("education.today"),
        1 => tr("education.tomorrow"),
        -1 => tr("education.yesterday"),
        _ => weekday_date_label(local.date_naive()),
    };
    format!("{day}, {}", local.format(clock_format()))
}

pub fn due_text(item: &WorkItem, now: DateTime<Utc>, zone: Zone) -> String {
    match item.assignment.due_at {
        Some(due) => tr_with("education.due", &[("time", &moment(due, now, zone))]),
        None => tr("education.no_due_date"),
    }
}

/// "Closes ..." only while the teacher still takes work: afterwards the state says it all.
pub fn close_text(item: &WorkItem, now: DateTime<Utc>, zone: Zone) -> Option<String> {
    let closes = item.assignment.closes_at.filter(|closes| *closes > now)?;
    let time = moment(closes, now, zone);
    Some(tr_with("education.closes", &[("time", &time)]))
}

pub fn status_text(item: &WorkItem, now: DateTime<Utc>, zone: Zone) -> Option<(String, Hsla)> {
    let submission = item.submission.as_ref();
    let at = |key: &str, time: fn(&Submission) -> Option<DateTime<Utc>>| {
        let label = tr(key);
        match submission.and_then(time) {
            Some(time) => format!("{label} · {}", moment(time, now, zone)),
            None => label,
        }
    };
    let submitted = |submission: &Submission| submission.submitted_at;
    let returned = |submission: &Submission| submission.returned_at;
    Some(match work_state(item, now).label {
        WorkLabel::Open => return None,
        WorkLabel::PastDue => (tr("education.past_due"), theme::red_soft()),
        WorkLabel::NotTurnedIn => (tr("education.not_turned_in"), theme::red_soft()),
        WorkLabel::TurnedIn => (at("education.turned_in", submitted), theme::green()),
        WorkLabel::Returned => (at("education.returned", returned), theme::green()),
        WorkLabel::ReturnedForRevision => (at("education.for_revision", returned), theme::amber()),
        WorkLabel::Excused => (tr("education.excused"), theme::text_muted()),
        WorkLabel::Unknown => (tr("education.state_unknown"), theme::amber()),
    })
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
    match block {
        TurnInBlock::UploadRunning => Some(tr("education.block_uploading")),
        TurnInBlock::UploadFailed => Some(tr("education.block_failed")),
        TurnInBlock::Wait => None,
    }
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
        UploadProblem::Work(problem) => problem_text(problem),
    }
}

pub fn notice_text(notice: &WorkNotice) -> String {
    let with_reason =
        |key: &str, problem: &WorkProblem| format!("{} {}", tr(key), problem_text(problem));
    match notice {
        WorkNotice::NotTurnedIn(problem) => with_reason("education.notice_not_turned_in", problem),
        WorkNotice::StillTurnedIn(problem) => {
            with_reason("education.notice_still_turned_in", problem)
        }
        WorkNotice::NotAdded(problem) => with_reason("education.notice_link_not_added", problem),
        WorkNotice::NotRemoved(problem) => with_reason("education.notice_not_removed", problem),
        WorkNotice::MissingFiles(names) => {
            tr_with("education.notice_missing", &[("names", &names.join(", "))])
        }
        WorkNotice::Unchecked(WorkAction::Undoing) => tr("education.notice_undo_unchecked"),
        WorkNotice::Unchecked(_) => tr("education.notice_unchecked"),
    }
}

pub fn resource_symbol(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::File => "draft",
        ResourceKind::Word => "description",
        ResourceKind::Excel => "table_chart",
        ResourceKind::PowerPoint => "present_to_all",
        ResourceKind::Media => "image",
        ResourceKind::Link => "link",
        ResourceKind::App => "open_in_new",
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
                resources: Vec::new(),
            },
            submission: Some(Submission {
                id: "s".into(),
                status: SubmissionStatus::Working,
                group: false,
                submitted_at: None,
                returned_at: None,
                resources_folder_url: None,
                resources: Vec::new(),
                submitted_resources: Vec::new(),
                feedback: None,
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
        assert!(due_text(&item(due), now, zone(0)).contains("today, 22:59"));
        assert!(due_text(&item(due), now, zone(1)).contains("today, 23:59"));
        // Two hours east the same instant is already the next day.
        assert!(due_text(&item(due), now, zone(2)).contains("tomorrow, 00:59"));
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
                WorkProblem::NotConfirmed,
                WorkProblem::Refused(Some(400)),
                WorkProblem::Refused(None),
            ] {
                let texts = [
                    notice_text(&WorkNotice::NotTurnedIn(problem.clone())),
                    notice_text(&WorkNotice::StillTurnedIn(problem.clone())),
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
