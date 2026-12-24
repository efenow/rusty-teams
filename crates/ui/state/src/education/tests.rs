use super::*;
use teams_core::education::{SubmissionStatus, WorkLabel};

fn state() -> EducationState {
    let store = Store::open_in_memory().unwrap();
    let mut state = EducationState::load(&store, true, false);
    let school = state.demo.clone().unwrap();
    let work = app_base::runtime::handle()
        .block_on(teams_core::education::load_class_work(
            &*school,
            "me",
            Utc::now(),
        ))
        .unwrap();
    state.put_work(work);
    state
}

#[test]
fn only_student_licences_turn_education_on() {
    for sku in [
        "M365EDU_A3_STUUSEBNFT",
        "STANDARDWOFFPACK_STUDENT",
        "standardwoffpack_iw_student",
    ] {
        assert!(is_student_licence(sku), "{sku}");
    }
    for sku in [
        "ENTERPRISEPACK",
        "SPE_E5",
        "STANDARDWOFFPACK_FACULTY",
        "POWER_BI_STANDARD",
        "SOME_STUDIO",
    ] {
        assert!(!is_student_licence(sku), "{sku}");
    }
}

#[test]
fn an_account_without_a_saved_answer_shows_nothing() {
    let store = Store::open_in_memory().unwrap();
    assert!(!EducationState::load(&store, false, false).student);
}

#[test]
fn the_demo_shows_every_state() {
    let state = state();
    let now = Utc::now();
    let labels: HashSet<String> = state
        .work
        .items
        .iter()
        .map(|item| format!("{:?}", work_state(item, now).label))
        .collect();
    for label in [
        WorkLabel::Open,
        WorkLabel::PastDue,
        WorkLabel::NotTurnedIn,
        WorkLabel::TurnedInLate,
        WorkLabel::Returned,
        WorkLabel::ReturnedForRevision,
        WorkLabel::Excused,
    ] {
        assert!(labels.contains(&format!("{label:?}")), "{label:?}");
    }
}

#[test]
fn a_tab_is_filtered_by_class_and_text() {
    let state = state();
    let now = Utc::now();
    let count = |class, query| state.tab_items(WorkTab::Upcoming, class, query, now).len();
    let all = count(None, "");
    assert!(all > 1);
    assert!(count(Some("demo-class-maths"), "") < all);
    assert_eq!(count(None, "CELL division"), 1);
    assert_eq!(count(None, "no such work"), 0);
}

fn upload(id: u64, state: UploadState) -> WorkUpload {
    WorkUpload {
        id,
        name: "a.docx".into(),
        path: PathBuf::new(),
        state,
        uploaded: None,
    }
}

#[test]
fn turn_in_waits_for_uploads_actions_and_a_server_read() {
    let mut state = state();
    let id = "demo-work-cells";
    assert_eq!(
        state.turn_in_block(id),
        Some(TurnInBlock::Wait),
        "only saved"
    );
    let item = state.item(id).unwrap().clone();
    state.put_item(item);
    assert_eq!(state.turn_in_block(id), None);
    assert!(state.may_edit(id));

    let failed = UploadState::Failed(UploadProblem::Work(WorkProblem::Offline));
    for (uploads, block) in [
        (
            vec![upload(1, UploadState::Waiting)],
            TurnInBlock::UploadRunning,
        ),
        (
            vec![upload(1, UploadState::Running(40))],
            TurnInBlock::UploadRunning,
        ),
        (vec![upload(1, failed.clone())], TurnInBlock::UploadFailed),
        (
            vec![upload(1, failed), upload(2, UploadState::Running(1))],
            TurnInBlock::UploadRunning,
        ),
    ] {
        state.progress_mut(id).uploads = uploads;
        assert_eq!(state.turn_in_block(id), Some(block));
    }
    state.progress_mut(id).uploads.clear();
    state.progress_mut(id).action = Some(WorkAction::TurningIn);
    assert_eq!(state.turn_in_block(id), Some(TurnInBlock::Wait));
    assert!(!state.may_edit(id));
    state.progress_mut(id).action = None;
    state.progress_mut(id).notice = Some(WorkNotice::Unchecked(WorkAction::TurningIn));
    assert_eq!(state.turn_in_block(id), Some(TurnInBlock::Wait));
    assert!(!state.may_edit(id));
}

#[test]
fn a_new_list_keeps_what_it_could_not_read() {
    let mut state = state();
    let mut work = state.work.clone();
    let before = work.items.len();
    work.items
        .retain(|item| item.assignment.class_id != "demo-class-history");
    work.unread_classes = vec!["demo-class-history".into()];
    for item in &mut work.items {
        item.assignment.resources.clear();
        item.submission = None;
    }
    state.put_work(work);
    assert_eq!(state.work.items.len(), before);
    let cells = state.item("demo-work-cells").unwrap();
    assert_eq!(cells.assignment.resources.len(), 2);
    // Neither a saved "Turned in" of a submission that was not read, nor of a class that was not.
    assert!(
        state
            .work
            .items
            .iter()
            .all(|item| item.submission.is_none())
    );
}

#[test]
fn read_only_mode_changes_nothing() {
    let store = Store::open_in_memory().unwrap();
    let mut read_only = EducationState::load(&store, true, true);
    read_only.put_item(state().work.items[0].clone());
    let id = read_only.work.items[0].assignment.id.clone();
    assert!(!read_only.may_edit(&id));
    assert_eq!(read_only.turn_in_block(&id), Some(TurnInBlock::ReadOnly));
}

#[test]
fn an_unknown_result_ends_with_an_answer() {
    use SubmissionStatus::{Submitted, Working};
    let not_confirmed = WorkProblem::NotConfirmed;
    for (action, status, notice) in [
        (WorkAction::TurningIn, Submitted, None),
        (
            WorkAction::TurningIn,
            Working,
            Some(WorkNotice::NotTurnedIn(not_confirmed.clone())),
        ),
        (WorkAction::Undoing, Working, None),
        (
            WorkAction::Undoing,
            Submitted,
            Some(WorkNotice::NotUndone(not_confirmed)),
        ),
    ] {
        let mut state = state();
        state.progress_mut("a").notice = Some(WorkNotice::Unchecked(action));
        state.settle_unchecked("a", Some(status));
        assert_eq!(state.progress("a").unwrap().notice, notice);
    }
}

#[test]
fn an_answer_without_a_state_keeps_the_warning() {
    for action in [WorkAction::TurningIn, WorkAction::Undoing] {
        for status in [None, Some(SubmissionStatus::Unknown)] {
            let mut state = state();
            let warning = Some(WorkNotice::Unchecked(action));
            state.progress_mut("a").notice = warning.clone();
            state.settle_unchecked("a", status);
            assert_eq!(state.progress("a").unwrap().notice, warning);
        }
    }
}

#[test]
fn an_assignment_that_left_the_list_stays_while_something_runs_on_it() {
    let mut state = state();
    let id = "demo-work-cells";
    let mut list = state.work.clone();
    list.items.retain(|item| item.assignment.id != id);
    state.progress_mut(id).action = Some(WorkAction::TurningIn);
    state.put_work(list.clone());
    assert!(state.item(id).is_some());
    state.progress_mut(id).action = None;
    state.put_work(list);
    assert!(state.item(id).is_none());
}

/// The shell opens a link with an update of the app state, so it must not run inside one.
#[gpui_kit::test]
fn a_link_of_an_assignment_opens(cx: &mut gpui_kit::TestAppContext) {
    use app_ui_kit::render::hooks::RenderHooks;
    use gpui_kit::AppContext as _;
    struct Opened(Vec<String>);
    impl gpui_kit::Global for Opened {}
    let store = Arc::new(Store::open_in_memory().unwrap());
    let mode = crate::app_state::Mode {
        demo: true,
        ..Default::default()
    };
    let app = cx.new(|_| crate::app_state::AppState::new(store, mode));
    cx.update(|cx| {
        cx.set_global(Opened(Vec::new()));
        cx.set_global(crate::app_state::AppHandle(app.clone()));
        cx.set_global(RenderHooks {
            open_profile_link: |_, _, _| false,
            jump_to_quoted: |_, _| {},
            inline_image: |_, _| None,
            open_link: |url, cx| {
                let app = cx.global::<crate::app_state::AppHandle>().0.clone();
                app.update(cx, |_, cx| cx.notify());
                cx.global_mut::<Opened>().0.push(url.to_owned());
            },
            copy_link: |_, _| {},
        });
    });
    let link = |url: &str| chatsvc::education::EduResource {
        id: "l".into(),
        kind: chatsvc::education::ResourceKind::Link,
        name: "Archive".into(),
        file_url: None,
        link: Some(url.into()),
        student_copy: false,
    };
    app.update(cx, |app, cx| {
        app.open_work_resource(&link("https://example.org/a"), cx);
        app.open_work_resource(&link("file:///etc/passwd"), cx);
    });
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(cx.global::<Opened>().0, ["https://example.org/a"]));
}

#[test]
fn an_account_that_is_no_student_any_more_keeps_nothing() {
    let mut state = state();
    state.open = Some(("class".into(), "work".into()));
    state.clear();
    assert!(!state.student && state.open.is_none());
    assert_eq!(state.work, ClassWork::default());
}

#[track_caller]
fn wait(cx: &mut gpui_kit::TestAppContext, done: impl Fn(&mut gpui_kit::TestAppContext) -> bool) {
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !done(cx) {
        assert!(std::time::Instant::now() < limit, "never happened");
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
}

fn no_file(_: &std::path::Path) -> Result<Vec<u8>, String> {
    Err("cannot read".into())
}

fn some_file(_: &std::path::Path) -> Result<Vec<u8>, String> {
    Ok(b"text".to_vec())
}

#[gpui_kit::test]
fn a_failed_file_blocks_the_turn_in_until_it_is_uploaded(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::AppContext as _;
    cx.executor().allow_parking();
    const ID: &str = "demo-work-cells";
    let store = Arc::new(Store::open_in_memory().unwrap());
    let mode = crate::app_state::Mode {
        demo: true,
        ..Default::default()
    };
    let app = cx.new(|_| crate::app_state::AppState::new(store, mode));
    app.update(cx, |app, cx| {
        // Without the own user id nothing loads, and the page says so.
        app.show_assignment("demo-class-biology", ID, cx);
        assert_eq!(app.education.open_problem, Some(WorkProblem::Offline));
        crate::demo::seed_directory(app);
        app.load_wanted_class_work(cx);
    });
    wait(cx, |cx| {
        app.read_with(cx, |app, _| app.education.may_edit(ID))
    });

    app.update(cx, |app, cx| {
        let paths = vec![
            PathBuf::from("/x/Essay.docx"),
            PathBuf::from("/x/Essay.docx"),
        ];
        app.add_work_files(ID, paths, no_file, cx);
        assert_eq!(
            app.education.turn_in_block(ID),
            Some(TurnInBlock::UploadRunning)
        );
        app.turn_in_work(ID, cx);
        assert_eq!(app.education.progress(ID).unwrap().action, None);
    });
    let block = |app: &crate::app_state::AppState| app.education.turn_in_block(ID);
    wait(cx, |cx| {
        app.read_with(cx, |app, _| block(app) == Some(TurnInBlock::UploadFailed))
    });
    let failed = app.read_with(cx, |app, _| {
        app.education.progress(ID).unwrap().uploads.clone()
    });
    assert_eq!(failed.len(), 2, "no failed file is dropped");

    app.update(cx, |app, cx| {
        app.turn_in_work(ID, cx);
        assert_eq!(app.education.progress(ID).unwrap().action, None);
        app.retry_work_upload(ID, failed[0].id, some_file, cx);
        app.retry_work_upload(ID, failed[1].id, some_file, cx);
    });
    wait(cx, |cx| app.read_with(cx, |app, _| block(app).is_none()));
    let names = |app: &crate::app_state::AppState| {
        let own = app.education.item(ID).unwrap().submission.clone().unwrap();
        let names: Vec<String> = own.resources.into_iter().map(|file| file.name).collect();
        (own.status, names)
    };
    let (status, files) = app.read_with(cx, |app, _| names(app));
    assert_eq!(status, SubmissionStatus::Working);
    assert_eq!(files[1..], ["Essay.docx", "Essay 1.docx"]);

    app.update(cx, |app, cx| {
        app.turn_in_work(ID, cx);
        // Picked while the turn-in runs: told, not dropped.
        assert!(!app.add_work_link(ID, "a".into(), "https://example.org".into(), cx));
        app.add_work_files(ID, vec![PathBuf::from("/x/Late.docx")], some_file, cx);
        let uploads = &app.education.progress(ID).unwrap().uploads;
        assert_eq!(uploads[0].state, UploadState::Failed(UploadProblem::NotNow));
        let id = uploads[0].id;
        app.drop_work_upload(ID, id, cx);
    });
    let status = |app: &crate::app_state::AppState| names(app).0;
    wait(cx, |cx| {
        app.read_with(cx, |app, _| status(app) == SubmissionStatus::Submitted)
    });
    app.read_with(cx, |app, _| {
        assert_eq!(app.education.progress(ID).unwrap().notice, None);
    });
    app.update(cx, |app, cx| app.undo_turn_in(ID, cx));
    wait(cx, |cx| {
        app.read_with(cx, |app, _| status(app) == SubmissionStatus::Working)
    });
}
