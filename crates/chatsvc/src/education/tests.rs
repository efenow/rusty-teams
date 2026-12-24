use std::sync::Mutex;

use super::*;

#[derive(Default)]
struct Canned {
    answers: Mutex<Vec<(u16, Value)>>,
    sent: Mutex<Vec<Request>>,
}

impl Canned {
    fn new(answers: Vec<(u16, Value)>) -> Education<Canned> {
        Education::with_transport(Canned {
            answers: Mutex::new(answers),
            sent: Mutex::default(),
        })
    }
}

impl EducationTransport for Canned {
    async fn send(&self, requests: Vec<Request>) -> Result<Vec<ApiResponse>> {
        let mut answers = self.answers.lock().unwrap();
        let mut sent = self.sent.lock().unwrap();
        Ok(requests
            .into_iter()
            .map(|request| {
                sent.push(request);
                let (status, body) = answers.remove(0);
                ApiResponse {
                    status,
                    body,
                    retry_after: None,
                }
            })
            .collect())
    }
}

fn path() -> SubmissionPath {
    SubmissionPath {
        class_id: "class-1".into(),
        assignment_id: "work-1".into(),
        submission_id: "sub-1".into(),
    }
}

#[tokio::test]
async fn paging_keeps_the_host_and_ends() {
    let client = Canned::new(vec![
        (
            200,
            json!({"value": [{"id": "a"}], "@odata.nextLink": "https://elsewhere.example/x?$skiptoken=2"}),
        ),
        (200, json!({"value": [{"id": "b", "status": "assigned"}]})),
    ]);
    let found = client.assignments("class-1").await.unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[1].class_id, "class-1");
    let sent = client.transport.sent.lock().unwrap();
    assert_eq!(
        sent[1].url,
        format!("{BASE}/classes/class-1/assignments?$skiptoken=2")
    );
}

#[tokio::test]
async fn a_service_that_refuses_the_parts_still_lists() {
    let client = Canned::new(vec![
        (400, json!({})),
        (200, json!({"value": [{"id": "a"}]})),
    ]);
    assert_eq!(client.assignments("class-1").await.unwrap().len(), 1);
    let client = Canned::new(vec![(403, json!({}))]);
    assert!(client.assignments("class-1").await.is_err());
}

#[tokio::test]
async fn an_assignment_opens_with_its_files_when_the_tags_are_refused() {
    let client = Canned::new(vec![(400, json!({})), (200, json!({"id": "a"}))]);
    client.assignment("class-1", "a").await.unwrap();
    let sent = client.transport.sent.lock().unwrap();
    assert!(sent[1].url.ends_with("/assignments/a?$expand=resources"));
}

#[test]
fn a_submission_names_its_student_and_an_assignment_its_tags() {
    let read = parse_submission(&json!({"id": "s", "recipient": {
        "@odata.type": "#microsoft.education.assignments.api.educationSubmissionIndividualRecipient",
        "userId": "user-1"}}))
    .unwrap();
    assert_eq!(read.owner_id.as_deref(), Some("user-1"));
    assert!(!read.group);
    let group = parse_submission(&json!({"id": "s", "recipient": {
        "@odata.type": "#microsoft.education.assignments.api.educationSubmissionGroupRecipient"}}))
    .unwrap();
    assert!(group.group && group.owner_id.is_none());
    let tagged = json!({"id": "a", "categories": [{"displayName": "Biology"}]});
    let tagged = parse_assignment("class-1", &tagged).unwrap();
    assert_eq!(tagged.categories, ["Biology"]);
}

#[tokio::test]
async fn a_list_without_items_is_an_error_not_an_empty_list() {
    let client = Canned::new(vec![(200, json!({}))]);
    assert!(client.classes().await.is_err());
}

#[test]
fn assignment_reads_rules_and_resources() {
    let value = json!({
        "id": "work-1", "displayName": "Essay", "status": "assigned",
        "instructions": {"content": "<p>Write</p>", "contentType": "html"},
        "dueDateTime": "2026-01-10T22:59:00Z", "closeDateTime": null,
        "allowLateSubmissions": false, "allowStudentsToAddResourcesToSubmission": true,
        "grading": {"maxPoints": 20},
        "resources": [
            {"id": "r1", "distributeForStudentWork": true, "resource": {
                "@odata.type": "#microsoft.education.assignments.api.educationWordResource",
                "displayName": "Task.docx", "fileUrl": "https://graph.microsoft.com/v1.0/drives/d/items/i"}},
            {"id": "r2", "resource": {"@odata.type": "#microsoft.graph.educationFormResource", "displayName": "Quiz"}}
        ]
    });
    let assignment = parse_assignment("class-1", &value).unwrap();
    assert!(assignment.instructions_html && assignment.students_can_add);
    assert!(!assignment.allows_late && assignment.closes_at.is_none());
    assert_eq!(assignment.max_points, Some(20.));
    assert_eq!(assignment.resources[0].kind, ResourceKind::Word);
    assert!(assignment.resources[0].student_copy);
    assert_eq!(assignment.resources[1].kind, ResourceKind::App);
}

#[test]
fn every_submission_state_is_read_and_an_unknown_one_is_not_turned_in() {
    for (name, status) in [
        ("working", SubmissionStatus::Working),
        ("submitted", SubmissionStatus::Submitted),
        ("returned", SubmissionStatus::Returned),
        ("reassigned", SubmissionStatus::Reassigned),
        ("excused", SubmissionStatus::Excused),
        ("somethingNew", SubmissionStatus::Unknown),
    ] {
        let read = parse_submission(&json!({"id": "s", "status": name})).unwrap();
        assert_eq!(read.status, status);
    }
}

#[test]
fn only_published_grades_and_feedback_are_shown() {
    let outcomes = |points: Value, feedback: Value| {
        json!({"id": "s", "status": "returned", "outcomes": [
            {"@odata.type": "#microsoft.education.assignments.api.educationPointsOutcome",
             "points": {"points": 3}, "publishedPoints": points},
            {"@odata.type": "#microsoft.education.assignments.api.educationFeedbackOutcome",
             "feedback": {"text": {"content": "draft"}}, "publishedFeedback": feedback},
        ]})
    };
    let hidden = parse_submission(&outcomes(Value::Null, Value::Null)).unwrap();
    assert_eq!((hidden.points, hidden.feedback), (None, None));
    let shown = parse_submission(&outcomes(
        json!({"points": 18.5}),
        json!({"text": {"content": "Well argued"}}),
    ))
    .unwrap();
    assert_eq!(shown.points, Some(18.5));
    assert_eq!(shown.feedback.as_deref(), Some("Well argued"));
}

#[tokio::test]
async fn one_unreadable_submission_does_not_hide_the_others() {
    let client = Canned::new(vec![
        (200, json!({"value": [{"id": "s1", "status": "submitted"}]})),
        (500, json!({})),
        (200, json!({"value": []})),
    ]);
    let ids = ["a".to_owned(), "b".to_owned(), "c".to_owned()];
    let read = client.submissions("class-1", &ids).await.unwrap();
    assert_eq!(
        read[0].as_ref().unwrap()[0].status,
        SubmissionStatus::Submitted
    );
    assert!(read[1].is_err());
    assert!(read[2].as_ref().unwrap().is_empty());
}

#[tokio::test]
async fn writes_go_to_the_submission_with_the_service_type_names() {
    let client = Canned::new(vec![
        (
            200,
            json!({"id": "sub-1", "resourcesFolderUrl": "https://graph.microsoft.com/v1.0/drives/d/items/f"}),
        ),
        (201, json!({})),
        (201, json!({})),
        (204, Value::Null),
        (200, json!({})),
        (200, json!({})),
    ]);
    let folder = client.set_up_folder(&path()).await.unwrap();
    assert!(folder.ends_with("/items/f"));
    let file = NewResource::File {
        name: "Essay.DOCX".into(),
        file_url: "https://graph.microsoft.com/v1.0/drives/d/items/i".into(),
    };
    let link = NewResource::Link {
        name: "Source".into(),
        url: "https://example.org/".into(),
    };
    client.add_resource(&path(), &file).await.unwrap();
    client.add_resource(&path(), &link).await.unwrap();
    client.remove_resource(&path(), "r/1").await.unwrap();
    client.submit(&path()).await.unwrap();
    client.unsubmit(&path()).await.unwrap();
    let sent = client.transport.sent.lock().unwrap();
    let root = format!("{BASE}/classes/class-1/assignments/work-1/submissions/sub-1");
    let urls: Vec<&str> = sent
        .iter()
        .map(|request| request.url.strip_prefix(root.as_str()).unwrap())
        .collect();
    assert_eq!(
        urls,
        [
            "/setUpResourcesFolder",
            "/resources",
            "/resources",
            "/resources/r%2F1",
            "/submit",
            "/unsubmit"
        ]
    );
    let kind = |index: usize| {
        sent[index]
            .body
            .as_ref()
            .and_then(|body| body.pointer("/resource/@odata.type"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    assert_eq!(
        kind(1).as_deref(),
        Some("#microsoft.education.assignments.api.educationWordResource")
    );
    assert_eq!(
        kind(2).as_deref(),
        Some("#microsoft.education.assignments.api.educationLinkResource")
    );
}

#[tokio::test]
async fn a_refused_write_is_an_error() {
    let client = Canned::new(vec![(400, json!({"error": {"message": "closed"}}))]);
    assert!(client.submit(&path()).await.is_err());
}

#[test]
fn plain_feedback_is_not_taken_for_html() {
    let feedback = |kind: &str| {
        parse_submission(&json!({"id": "s", "outcomes": [{
            "@odata.type": "#microsoft.education.assignments.api.educationFeedbackOutcome",
            "publishedFeedback": {"text": {"content": "use <main>", "contentType": kind}}}]}))
        .unwrap()
    };
    assert_eq!(feedback("text").feedback.as_deref(), Some("use <main>"));
    assert!(!feedback("text").feedback_html);
    assert!(feedback("html").feedback_html);
}
