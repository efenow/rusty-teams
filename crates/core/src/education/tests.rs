use std::collections::VecDeque;
use std::sync::Mutex;

use chatsvc::education::ResourceKind;
use chrono::TimeZone as _;
use serde_json::{Value, json};

use super::*;
use crate::error::Error;

fn api(status: u16, body: Value) -> Error {
    Error::Graph(graph::Error::Session(session::Error::api(
        status, "url", body,
    )))
}

fn at(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 3, day, 12, 0, 0).unwrap()
}

fn resource(id: &str, name: &str) -> EduResource {
    EduResource {
        id: id.into(),
        kind: ResourceKind::Word,
        name: name.into(),
        file_url: Some(format!(
            "https://graph.microsoft.com/v1.0/drives/d/items/{id}"
        )),
        link: None,
        student_copy: false,
    }
}

fn assignment() -> Assignment {
    Assignment {
        id: "work-1".into(),
        class_id: "class-1".into(),
        title: "Essay".into(),
        status: AssignmentStatus::Assigned,
        instructions: None,
        instructions_html: false,
        assigned_at: None,
        due_at: Some(at(10)),
        closes_at: None,
        allows_late: true,
        students_can_add: true,
        max_points: None,
        web_url: None,
        categories: Vec::new(),
        resources: Vec::new(),
    }
}

fn submission(status: SubmissionStatus, resources: Vec<EduResource>) -> Submission {
    Submission {
        id: "sub-1".into(),
        owner_id: None,
        status,
        group: false,
        submitted_at: None,
        returned_at: None,
        resources_folder_url: None,
        resources,
        submitted_resources: Vec::new(),
        feedback: None,
        feedback_html: false,
        points: None,
    }
}

fn path() -> SubmissionPath {
    SubmissionPath {
        class_id: "class-1".into(),
        assignment_id: "work-1".into(),
        submission_id: "sub-1".into(),
    }
}

/// What the fake server does with a write.
#[derive(Clone, Copy, PartialEq)]
enum Write {
    Works,
    /// Done, but the answer is lost.
    DoneThenLost,
    /// Never arrives.
    Lost,
    Refused(u16),
    /// Answered with success, and nothing changes.
    Ignored,
}

struct Server {
    assignment: Mutex<std::result::Result<Assignment, u16>>,
    submission: Mutex<Submission>,
    /// Statuses the next reads of the submission fail with; 0 stands for no connection, 200 works.
    reads: Mutex<VecDeque<u16>>,
    /// Reads that fail once a write was sent.
    reads_after_write: Mutex<VecDeque<u16>>,
    write: Write,
    /// The submit forgets this file.
    forgets: Option<&'static str>,
    upload: Option<u16>,
    log: Mutex<Vec<&'static str>>,
}

impl Server {
    fn new(submission: Submission) -> Self {
        Server {
            assignment: Mutex::new(Ok(assignment())),
            submission: Mutex::new(submission),
            reads: Mutex::default(),
            reads_after_write: Mutex::default(),
            write: Write::Works,
            forgets: None,
            upload: None,
            log: Mutex::default(),
        }
    }

    fn calls(&self) -> Vec<&'static str> {
        self.log.lock().unwrap().clone()
    }

    fn write(&self, name: &'static str, change: impl FnOnce(&mut Submission)) -> Result<()> {
        self.log.lock().unwrap().push(name);
        *self.reads.lock().unwrap() = std::mem::take(&mut *self.reads_after_write.lock().unwrap());
        if matches!(self.write, Write::Works | Write::DoneThenLost) {
            change(&mut self.submission.lock().unwrap());
        }
        match self.write {
            Write::Works | Write::Ignored => Ok(()),
            Write::DoneThenLost | Write::Lost => Err(api(0, json!("timeout"))),
            Write::Refused(status) => Err(api(status, json!({}))),
        }
    }
}

impl WorkRemote for Server {
    async fn classes(&self) -> Result<Vec<EduClass>> {
        Ok(["class-1", "class-2"]
            .map(|id| EduClass {
                id: id.into(),
                name: id.into(),
            })
            .to_vec())
    }

    async fn assignments(&self, class_id: &str) -> Result<Vec<Assignment>> {
        if class_id == "class-2" {
            return Err(api(500, json!({})));
        }
        let mut hidden = assignment();
        hidden.status = AssignmentStatus::Inactive;
        Ok(vec![assignment(), hidden, assignment()])
    }

    async fn assignment(&self, _: &str, _: &str) -> Result<Assignment> {
        self.assignment
            .lock()
            .unwrap()
            .clone()
            .map_err(|status| api(status, json!({})))
    }

    async fn submissions(&self, _: &str, ids: &[String]) -> Result<Vec<Result<Vec<Submission>>>> {
        let own = self.submission.lock().unwrap().clone();
        let mut read = vec![Ok(vec![own])];
        read.resize_with(ids.len(), || Err(api(500, json!({}))));
        Ok(read)
    }

    async fn submission(&self, _: &SubmissionPath) -> Result<Submission> {
        match self.reads.lock().unwrap().pop_front() {
            None | Some(200) => Ok(self.submission.lock().unwrap().clone()),
            Some(status) => Err(api(status, json!({}))),
        }
    }

    async fn set_up_folder(&self, _: &SubmissionPath) -> Result<String> {
        self.log.lock().unwrap().push("folder");
        Ok("https://graph.microsoft.com/v1.0/drives/d/items/folder".into())
    }

    async fn upload(
        &self,
        folder: DriveFolder,
        name: &str,
        _: &[u8],
        progress: &(dyn Fn(u8) + Send + Sync),
    ) -> Result<UploadedFile> {
        self.log.lock().unwrap().push("upload");
        if let Some(status) = self.upload {
            return Err(api(status, json!({})));
        }
        progress(100);
        Ok(UploadedFile {
            drive_id: folder.drive_id,
            item_id: "new-item".into(),
            name: name.into(),
            web_url: String::new(),
            web_dav_url: None,
            etag: String::new(),
            home_drive: false,
        })
    }

    async fn delete_upload(&self, _: &UploadedFile) -> Result<()> {
        self.log.lock().unwrap().push("delete upload");
        Ok(())
    }

    async fn add_resource(&self, _: &SubmissionPath, new: &NewResource) -> Result<()> {
        let mut added = resource("r-new", "");
        match new {
            NewResource::File { name, file_url } => {
                added.name = name.clone();
                added.file_url = Some(file_url.clone());
            }
            NewResource::Link { name, url } => {
                added.name = name.clone();
                added.kind = ResourceKind::Link;
                added.file_url = None;
                added.link = Some(url.clone());
            }
        }
        self.write("attach", |submission| submission.resources.push(added))
    }

    async fn remove_resource(&self, _: &SubmissionPath, id: &str) -> Result<()> {
        self.write("remove", |submission| {
            submission.resources.retain(|resource| resource.id != id)
        })
    }

    async fn submit(&self, _: &SubmissionPath) -> Result<()> {
        self.write("submit", |submission| {
            submission.status = SubmissionStatus::Submitted;
            submission.submitted_resources = submission.resources.clone();
            submission
                .submitted_resources
                .retain(|resource| Some(resource.name.as_str()) != self.forgets);
        })
    }

    async fn unsubmit(&self, _: &SubmissionPath) -> Result<()> {
        self.write("unsubmit", |submission| {
            submission.status = SubmissionStatus::Working
        })
    }
}

fn working() -> Server {
    Server::new(submission(
        SubmissionStatus::Working,
        vec![resource("r1", "Essay.docx")],
    ))
}

fn shown() -> Vec<EduResource> {
    vec![resource("r1", "Essay.docx")]
}

fn problem(result: TurnInResult) -> WorkProblem {
    match result {
        TurnInResult::NotTurnedIn { problem, .. } => problem,
        other => panic!("expected not turned in, got {other:?}"),
    }
}

fn is_turned_in(result: &TurnInResult) -> bool {
    matches!(result, TurnInResult::TurnedIn(submission) if missing_files(submission).is_empty())
}

#[tokio::test]
async fn a_turn_in_is_confirmed_by_the_server() {
    let server = working();
    assert!(is_turned_in(&turn_in(&server, &path(), &shown()).await));
    assert_eq!(server.calls(), ["submit"]);
}

#[tokio::test]
async fn an_accepted_request_that_changed_nothing_is_no_answer() {
    let mut server = working();
    server.write = Write::Ignored;
    let result = turn_in(&server, &path(), &shown()).await;
    assert_eq!(result, TurnInResult::Unknown);
    assert_eq!(server.calls(), ["submit"]);
}

#[tokio::test]
async fn after_a_timeout_only_the_server_says_turned_in_and_nothing_is_sent_twice() {
    let mut server = working();
    server.write = Write::DoneThenLost;
    assert!(is_turned_in(&turn_in(&server, &path(), &shown()).await));
    assert_eq!(server.calls(), ["submit"]);

    let mut server = working();
    server.write = Write::Lost;
    // The request may still be carried out: "not turned in" would be a guess.
    let result = turn_in(&server, &path(), &shown()).await;
    assert_eq!(result, TurnInResult::Unknown);
    assert_eq!(server.calls(), ["submit"]);
}

#[tokio::test(start_paused = true)]
async fn an_upload_given_up_leaves_the_drive_unless_the_work_holds_it() {
    let file = |item_id: &str| UploadedFile {
        drive_id: "d".into(),
        item_id: item_id.into(),
        name: "Essay.docx".into(),
        web_url: String::new(),
        web_dav_url: None,
        etag: String::new(),
        home_drive: false,
    };
    let server = working();
    let held = discard_upload(&server, &path(), &file("r1")).await.unwrap();
    assert!(held.is_some() && server.calls().is_empty());
    let gone = discard_upload(&server, &path(), &file("other")).await;
    assert_eq!(gone, Ok(None));
    assert_eq!(server.calls(), ["delete upload"]);
}

#[tokio::test(start_paused = true)]
async fn a_link_the_work_already_holds_is_not_added_again() {
    let server = working();
    for _ in 0..2 {
        let after = add_work_link(&server, &path(), "Link", "https://example.org")
            .await
            .unwrap();
        assert_eq!(after.resources.len(), 2);
    }
    assert_eq!(server.calls(), ["attach"]);
}

#[tokio::test]
async fn an_unreadable_state_after_the_request_is_unknown() {
    for write in [Write::Works, Write::Lost] {
        let mut server = working();
        server.write = write;
        *server.reads_after_write.lock().unwrap() = [0, 0, 500, 0].into();
        let result = turn_in(&server, &path(), &shown()).await;
        assert_eq!(result, TurnInResult::Unknown);
    }
}

#[tokio::test]
async fn offline_sends_nothing() {
    let server = working();
    *server.reads.lock().unwrap() = [0].into();
    let result = turn_in(&server, &path(), &shown()).await;
    assert_eq!(problem(result), WorkProblem::Offline);
    assert!(server.calls().is_empty());
}

#[tokio::test]
async fn a_deleted_closed_or_forbidden_assignment_sends_nothing() {
    for (status, expected) in [
        (404, WorkProblem::Deleted),
        (403, WorkProblem::NoAccess),
        (0, WorkProblem::Offline),
    ] {
        let server = working();
        *server.assignment.lock().unwrap() = Err(status);
        assert_eq!(problem(turn_in(&server, &path(), &shown()).await), expected);
        assert!(server.calls().is_empty());
    }
    let server = working();
    let mut inactive = assignment();
    inactive.status = AssignmentStatus::Inactive;
    *server.assignment.lock().unwrap() = Ok(inactive);
    assert_eq!(
        problem(turn_in(&server, &path(), &shown()).await),
        WorkProblem::Closed
    );
    assert!(server.calls().is_empty());
}

#[tokio::test]
async fn files_changed_elsewhere_stop_the_turn_in() {
    let server = working();
    let result = turn_in(&server, &path(), &[]).await;
    assert_eq!(problem(result), WorkProblem::Changed);
    assert!(server.calls().is_empty());
}

#[tokio::test]
async fn work_turned_in_elsewhere_is_shown_and_not_sent_again() {
    let mut held = submission(SubmissionStatus::Submitted, shown());
    held.submitted_resources = shown();
    let server = Server::new(held);
    assert!(is_turned_in(&turn_in(&server, &path(), &shown()).await));
    assert!(server.calls().is_empty());
}

#[tokio::test]
async fn a_file_the_server_lost_is_named() {
    let mut server = Server::new(submission(
        SubmissionStatus::Working,
        vec![resource("r1", "Essay.docx"), resource("r2", "Notes.docx")],
    ));
    server.forgets = Some("Notes.docx");
    let shown = server.submission.lock().unwrap().resources.clone();
    match turn_in(&server, &path(), &shown).await {
        TurnInResult::TurnedIn(held) => assert_eq!(missing_files(&held), ["Notes.docx"]),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn returned_work_can_be_turned_in_again_and_excused_work_cannot() {
    for status in [SubmissionStatus::Returned, SubmissionStatus::Reassigned] {
        let server = Server::new(submission(status, shown()));
        assert!(is_turned_in(&turn_in(&server, &path(), &shown()).await));
    }
    for status in [SubmissionStatus::Excused, SubmissionStatus::Unknown] {
        let server = Server::new(submission(status, shown()));
        let result = turn_in(&server, &path(), &shown()).await;
        assert_eq!(problem(result), WorkProblem::Changed);
        assert!(server.calls().is_empty());
    }
}

#[tokio::test]
async fn a_refused_turn_in_names_the_reason() {
    for (status, expected) in [
        (403, WorkProblem::NoAccess),
        (404, WorkProblem::Deleted),
        (423, WorkProblem::Locked),
        (400, WorkProblem::Refused(Some(400))),
    ] {
        let mut server = working();
        server.write = Write::Refused(status);
        assert_eq!(problem(turn_in(&server, &path(), &shown()).await), expected);
    }
}

#[tokio::test]
async fn undo_follows_the_server_too() {
    let submitted = || Server::new(submission(SubmissionStatus::Submitted, shown()));
    for write in [Write::Works, Write::DoneThenLost] {
        let mut server = submitted();
        server.write = write;
        assert!(matches!(
            undo_turn_in(&server, &path()).await,
            UndoResult::Undone(_)
        ));
    }
    // Still turned in as far as the server shows, but the request may be on its way.
    for write in [Write::Lost, Write::Ignored] {
        let mut server = submitted();
        server.write = write;
        assert_eq!(undo_turn_in(&server, &path()).await, UndoResult::Unknown);
    }
    let mut server = submitted();
    server.write = Write::Refused(403);
    assert!(matches!(
        undo_turn_in(&server, &path()).await,
        UndoResult::NotUndone {
            problem: WorkProblem::NoAccess,
            submission: Some(_),
        }
    ));
    let server = submitted();
    *server.reads_after_write.lock().unwrap() = [0, 0, 0, 0].into();
    assert_eq!(undo_turn_in(&server, &path()).await, UndoResult::Unknown);
    let server = Server::new(submission(SubmissionStatus::Returned, shown()));
    assert!(matches!(
        undo_turn_in(&server, &path()).await,
        UndoResult::NotUndone {
            problem: WorkProblem::Changed,
            ..
        }
    ));
    assert!(server.calls().is_empty());
}

#[tokio::test]
async fn an_early_read_does_not_stand_for_a_lost_later_one() {
    let mut server = Server::new(submission(SubmissionStatus::Submitted, shown()));
    server.write = Write::Ignored;
    *server.reads_after_write.lock().unwrap() = [200, 0, 0, 0].into();
    assert_eq!(undo_turn_in(&server, &path()).await, UndoResult::Unknown);
    let mut server = working();
    server.write = Write::Ignored;
    *server.reads_after_write.lock().unwrap() = [200, 0, 0, 0].into();
    let result = turn_in(&server, &path(), &shown()).await;
    assert_eq!(result, TurnInResult::Unknown);
}

#[test]
fn somebody_elses_submission_is_never_the_own_one() {
    let of = |id: &str, owner: Option<&str>| {
        let mut one = submission(SubmissionStatus::Submitted, Vec::new());
        one.id = id.into();
        one.owner_id = owner.map(str::to_owned);
        one
    };
    let own = |list: Vec<Submission>| own_submission(list, "ME").map(|one| one.id);
    let class = vec![
        of("a", Some("ana")),
        of("b", Some("me")),
        of("c", Some("cem")),
    ];
    assert_eq!(own(class).as_deref(), Some("b"));
    assert_eq!(own(vec![of("a", Some("ana"))]), None);
    assert_eq!(own(vec![of("group", None)]).as_deref(), Some("group"));
    assert_eq!(own(vec![of("x", None), of("y", None)]), None);
    assert_eq!(own(Vec::new()), None);
}

#[tokio::test]
async fn upload_attach_and_turn_in_run_in_order() {
    let server = Server::new(submission(SubmissionStatus::Working, Vec::new()));
    let seen = Mutex::new(Vec::new());
    let progress = |percent| seen.lock().unwrap().push(percent);
    let after = add_work_file(&server, &path(), "Essay.docx", b"text", None, &progress)
        .await
        .unwrap();
    assert_eq!(after.resources.len(), 1);
    assert_eq!(seen.into_inner().unwrap(), [100]);
    assert!(is_turned_in(
        &turn_in(&server, &path(), &after.resources).await
    ));
    assert_eq!(server.calls(), ["folder", "upload", "attach", "submit"]);
}

#[tokio::test]
async fn a_second_file_with_the_same_name_gets_a_number() {
    let server = working();
    let after = add_work_file(&server, &path(), "essay.docx", b"text", None, &|_| {})
        .await
        .unwrap();
    assert_eq!(after.resources[1].name, "essay 1.docx");
    assert_eq!(numbered(".env", &[]), ".env");
    assert_eq!(numbered("README", &[resource("a", "README")]), "README 1");
}

#[tokio::test]
async fn a_failed_upload_attaches_nothing() {
    for (status, expected) in [
        (0, WorkProblem::Offline),
        (404, WorkProblem::UploadFailed),
        (416, WorkProblem::UploadFailed),
        (409, WorkProblem::UploadFailed),
        (423, WorkProblem::Locked),
        (507, WorkProblem::StorageFull),
        (403, WorkProblem::NoAccess),
    ] {
        let mut server = working();
        server.upload = Some(status);
        let result = add_work_file(&server, &path(), "New.docx", b"text", None, &|_| {}).await;
        assert_eq!(result, Err(expected.into()), "{status}");
        assert!(!server.calls().contains(&"attach"));
    }
}

#[tokio::test]
async fn an_attach_with_a_lost_answer_is_looked_up_and_its_file_is_kept() {
    let mut server = working();
    server.write = Write::DoneThenLost;
    let result = add_work_file(&server, &path(), "New.docx", b"text", None, &|_| {}).await;
    assert_eq!(result.unwrap().resources.len(), 2);

    let mut server = working();
    server.write = Write::Lost;
    let result = add_work_file(&server, &path(), "New.docx", b"text", None, &|_| {}).await;
    let failure = result.unwrap_err();
    assert_eq!(failure.problem, WorkProblem::Offline);
    assert!(failure.uploaded.is_some());
    assert!(!server.calls().contains(&"delete upload"));

    // Refused, but the submission cannot be read: nothing proves the file is unused.
    let mut server = working();
    server.write = Write::Refused(403);
    *server.reads_after_write.lock().unwrap() = [403, 403, 403, 403].into();
    let result = add_work_file(&server, &path(), "New.docx", b"text", None, &|_| {}).await;
    let failure = result.unwrap_err();
    assert_eq!(failure.problem, WorkProblem::Unclear);
    assert!(failure.uploaded.is_some());
    assert!(!server.calls().contains(&"delete upload"));
}

#[tokio::test]
async fn a_retry_never_attaches_the_same_file_twice() {
    // The first attach worked, but every answer after it was lost.
    let mut server = working();
    server.write = Write::DoneThenLost;
    *server.reads_after_write.lock().unwrap() = [0, 0, 0, 0].into();
    let first = add_work_file(&server, &path(), "New.docx", b"text", None, &|_| {}).await;
    let uploaded = first.unwrap_err().uploaded;
    let again = add_work_file(&server, &path(), "New.docx", b"text", uploaded, &|_| {}).await;
    assert_eq!(again.unwrap().resources.len(), 2);
    assert_eq!(server.calls(), ["folder", "upload", "attach"]);

    // The first attach never arrived: the retry attaches what is already uploaded.
    let mut server = working();
    server.write = Write::Lost;
    let first = add_work_file(&server, &path(), "New.docx", b"text", None, &|_| {}).await;
    let uploaded = first.unwrap_err().uploaded;
    server.write = Write::Works;
    let again = add_work_file(&server, &path(), "New.docx", b"text", uploaded, &|_| {}).await;
    assert_eq!(again.unwrap().resources.len(), 2);
    assert_eq!(server.calls(), ["folder", "upload", "attach", "attach"]);
}

#[tokio::test]
async fn a_refused_attach_removes_the_upload() {
    let mut server = working();
    server.write = Write::Refused(400);
    let result = add_work_file(&server, &path(), "New.docx", b"text", None, &|_| {}).await;
    assert_eq!(result, Err(WorkProblem::Refused(Some(400)).into()));
    assert!(server.calls().contains(&"delete upload"));
}

#[tokio::test]
async fn turned_in_or_full_work_takes_no_files() {
    let server = Server::new(submission(SubmissionStatus::Submitted, shown()));
    let result = add_work_file(&server, &path(), "New.docx", b"text", None, &|_| {}).await;
    assert_eq!(result, Err(WorkProblem::AlreadyTurnedIn.into()));
    let full = (0..MAX_WORK_RESOURCES).map(|number| resource(&number.to_string(), "x"));
    let server = Server::new(submission(SubmissionStatus::Working, full.collect()));
    let result = add_work_link(&server, &path(), "Link", "https://example.org").await;
    assert_eq!(result, Err(WorkProblem::TooManyFiles));
    assert!(server.calls().is_empty());
}

#[tokio::test]
async fn links_are_added_and_work_is_removed() {
    let server = working();
    let after = add_work_link(&server, &path(), "Link", "https://example.org")
        .await
        .unwrap();
    assert_eq!(after.resources.len(), 2);
    let after = remove_work(&server, &path(), "r1").await.unwrap();
    assert_eq!(after.resources.len(), 1);
    let mut server = working();
    server.write = Write::Ignored;
    let result = remove_work(&server, &path(), "r1").await;
    assert_eq!(result, Err(WorkProblem::NotRemoved));
    let server = working();
    *server.reads_after_write.lock().unwrap() = [0, 0, 0, 0].into();
    let result = remove_work(&server, &path(), "r1").await;
    assert_eq!(result, Err(WorkProblem::Unclear));
}

#[test]
fn a_file_that_arrives_meanwhile_is_not_taken_for_the_link() {
    let before = submission(SubmissionStatus::Working, shown());
    let mut after = before.clone();
    after.resources.push(resource("r2", "Upload.docx"));
    assert!(!has_new_link(&before, &after));
    // One file removed and the link added: as many as before.
    let mut link = resource("r3", "Link");
    link.kind = ResourceKind::Link;
    after.resources = vec![link];
    assert!(has_new_link(&before, &after));
}

#[tokio::test]
async fn one_broken_class_or_submission_leaves_the_rest() {
    let work = load_class_work(&working(), "me", at(1)).await.unwrap();
    assert_eq!(work.classes.len(), 2);
    assert_eq!(work.items.len(), 2, "inactive assignments are not listed");
    assert!(work.items[0].submission.is_some());
    assert!(work.items[1].submission.is_none());
    assert_eq!(work.unread_classes, ["class-2"]);
}

fn item(status: SubmissionStatus, change: impl FnOnce(&mut Assignment)) -> WorkItem {
    let mut assignment = assignment();
    change(&mut assignment);
    WorkItem {
        assignment,
        submission: Some(submission(status, Vec::new())),
    }
}

#[test]
fn every_state_has_its_label_and_actions() {
    use SubmissionStatus::*;
    let (before, after) = (at(5), at(15));
    let no_late = |assignment: &mut Assignment| assignment.allows_late = false;
    let closed = |assignment: &mut Assignment| assignment.closes_at = Some(at(12));
    let cases = [
        (
            item(Working, |_| {}),
            before,
            WorkLabel::Open,
            WorkTab::Upcoming,
            Some(TurnInKind::First),
            false,
        ),
        (
            item(Working, |_| {}),
            after,
            WorkLabel::PastDue,
            WorkTab::PastDue,
            Some(TurnInKind::Late),
            false,
        ),
        (
            item(Working, no_late),
            after,
            WorkLabel::NotTurnedIn,
            WorkTab::PastDue,
            None,
            false,
        ),
        (
            item(Working, closed),
            after,
            WorkLabel::NotTurnedIn,
            WorkTab::PastDue,
            None,
            false,
        ),
        (
            item(Submitted, |_| {}),
            before,
            WorkLabel::TurnedIn,
            WorkTab::Completed,
            None,
            true,
        ),
        (
            item(Submitted, |_| {}),
            after,
            WorkLabel::TurnedIn,
            WorkTab::Completed,
            None,
            true,
        ),
        (
            item(Submitted, closed),
            after,
            WorkLabel::TurnedIn,
            WorkTab::Completed,
            None,
            false,
        ),
        (
            item(Returned, |_| {}),
            before,
            WorkLabel::Returned,
            WorkTab::Completed,
            Some(TurnInKind::Again),
            false,
        ),
        (
            item(Returned, closed),
            after,
            WorkLabel::Returned,
            WorkTab::Completed,
            None,
            false,
        ),
        (
            item(Reassigned, |_| {}),
            before,
            WorkLabel::ReturnedForRevision,
            WorkTab::Upcoming,
            Some(TurnInKind::Again),
            false,
        ),
        (
            item(Reassigned, closed),
            after,
            WorkLabel::ReturnedForRevision,
            WorkTab::Completed,
            None,
            false,
        ),
        (
            item(Excused, |_| {}),
            before,
            WorkLabel::Excused,
            WorkTab::Completed,
            None,
            false,
        ),
        (
            item(Unknown, |_| {}),
            before,
            WorkLabel::Unknown,
            WorkTab::Upcoming,
            None,
            false,
        ),
    ];
    for (index, (item, now, label, tab, turn_in, can_undo)) in cases.into_iter().enumerate() {
        let state = work_state(&item, now);
        assert_eq!((state.label, state.tab), (label, tab), "case {index}");
        assert_eq!(
            (state.turn_in, state.can_undo),
            (turn_in, can_undo),
            "case {index}"
        );
        assert_eq!(state.can_edit, turn_in.is_some(), "case {index}");
    }
}

#[test]
fn work_turned_in_after_the_due_date_says_late() {
    for (day, label) in [(9, WorkLabel::TurnedIn), (12, WorkLabel::TurnedInLate)] {
        let mut item = item(SubmissionStatus::Submitted, |_| {});
        item.submission.as_mut().unwrap().submitted_at = Some(at(day));
        assert_eq!(work_state(&item, at(15)).label, label);
    }
}

#[test]
fn work_without_a_due_date_stays_open_and_unread_work_offers_nothing() {
    let undated = item(SubmissionStatus::Working, |work| work.due_at = None);
    assert_eq!(work_state(&undated, at(28)).label, WorkLabel::Open);
    let locked = item(SubmissionStatus::Working, |work| {
        work.students_can_add = false
    });
    let state = work_state(&locked, at(5));
    assert!(!state.can_edit && state.turn_in.is_some());
    let mut unread = item(SubmissionStatus::Working, |_| {});
    unread.submission = None;
    let state = work_state(&unread, at(5));
    assert_eq!(state.label, WorkLabel::Unknown);
    assert!(state.turn_in.is_none() && !state.can_edit);
}

#[test]
fn tabs_are_sorted_like_teams() {
    let dated = |title: &str, due: Option<u32>, turned_in: Option<u32>| {
        let mut item = item(SubmissionStatus::Working, |work| {
            work.title = title.into();
            work.due_at = due.map(at);
        });
        item.submission.as_mut().unwrap().submitted_at = turned_in.map(at);
        item
    };
    let all = [
        dated("none", None, Some(3)),
        dated("late", Some(20), Some(9)),
        dated("soon", Some(10), None),
    ];
    let order = |tab| {
        let mut items: Vec<&WorkItem> = all.iter().collect();
        sort_tab(tab, &mut items);
        items
            .iter()
            .map(|item| item.assignment.title.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(order(WorkTab::Upcoming), ["soon", "late", "none"]);
    assert_eq!(order(WorkTab::PastDue), ["late", "soon", "none"]);
    assert_eq!(order(WorkTab::Completed), ["late", "soon", "none"]);
}

#[test]
fn saved_class_work_reads_back() {
    let work = ClassWork {
        items: vec![item(SubmissionStatus::Reassigned, |_| {})],
        loaded_at: Some(at(1)),
        ..ClassWork::default()
    };
    let text = serde_json::to_string(&work).unwrap();
    assert_eq!(serde_json::from_str::<ClassWork>(&text).unwrap(), work);
}

#[test]
fn a_class_without_a_name_takes_the_one_of_its_team() {
    let class = |id: &str, name: &str| EduClass {
        id: id.into(),
        name: name.into(),
    };
    let team = |id: &str, name: &str| {
        serde_json::from_value::<graph::Team>(json!({"id": id, "displayName": name})).unwrap()
    };
    let mut classes = [class("a-1", ""), class("b-2", "Kept"), class("c-3", "")];
    name_classes(
        &mut classes,
        &[team("A-1", "Biology"), team("b-2", "Other")],
    );
    assert_eq!(classes.map(|class| class.name), ["Biology", "Kept", ""]);
}
