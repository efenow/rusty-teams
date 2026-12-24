use super::*;
use teams_core::education::{SubmissionStatus, WorkLabel};

fn state() -> EducationState {
    let store = Store::open_in_memory().unwrap();
    let mut state = EducationState::load(&store, true);
    let school = state.demo.clone().unwrap();
    let work = app_base::runtime::handle()
        .block_on(teams_core::education::load_class_work(&*school, Utc::now()))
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
    ] {
        assert!(!is_student_licence(sku), "{sku}");
    }
}

#[test]
fn an_account_without_a_saved_answer_shows_nothing() {
    let store = Store::open_in_memory().unwrap();
    assert!(!EducationState::load(&store, false).student);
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
        WorkLabel::TurnedIn,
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
    let status = cells.submission.as_ref().unwrap().status;
    assert_eq!(status, SubmissionStatus::Working);
}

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
        app.show_assignment("demo-class-biology", ID, cx)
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

    app.update(cx, |app, cx| app.turn_in_work(ID, cx));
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
