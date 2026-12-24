//! A school in memory for `--demo`. It answers like the Assignments service, so the demo runs
//! the same upload and turn-in code as a real account.

use std::sync::Mutex;
use std::time::Duration;

use chatsvc::education::{
    Assignment, AssignmentStatus, EduClass, EduResource, NewResource, ResourceKind, Submission,
    SubmissionPath, SubmissionStatus,
};
use chrono::{DateTime, Duration as Days, Utc};
use graph::{DriveFolder, UploadedFile};
use teams_core::education::{WorkItem, WorkRemote};
use teams_core::{Error, Result};

const FOLDER: &str = "https://graph.microsoft.com/v1.0/drives/demo-drive/items/demo-folder";
const ANSWER_TIME: Duration = Duration::from_millis(350);

pub struct DemoSchool {
    items: Mutex<Vec<WorkItem>>,
    added: Mutex<u32>,
}

fn file(id: &str, kind: ResourceKind, name: &str, student_copy: bool) -> EduResource {
    EduResource {
        id: id.to_owned(),
        kind,
        name: name.to_owned(),
        file_url: Some(format!(
            "https://graph.microsoft.com/v1.0/drives/demo-drive/items/{id}"
        )),
        link: None,
        student_copy,
    }
}

fn work(class: &str, id: &str, title: &str, due: Option<DateTime<Utc>>) -> WorkItem {
    WorkItem {
        assignment: Assignment {
            id: id.to_owned(),
            class_id: class.to_owned(),
            title: title.to_owned(),
            status: AssignmentStatus::Assigned,
            instructions: None,
            instructions_html: false,
            assigned_at: None,
            due_at: due,
            closes_at: None,
            allows_late: true,
            students_can_add: true,
            max_points: None,
            web_url: Some("https://teams.microsoft.com/".to_owned()),
            categories: Vec::new(),
            resources: Vec::new(),
        },
        submission: Some(Submission {
            id: format!("{id}-own"),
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

const BIOLOGY: &str = "demo-class-biology";
const HISTORY: &str = "demo-class-history";
const MATHS: &str = "demo-class-maths";

fn demo_work(now: DateTime<Utc>) -> Vec<WorkItem> {
    let day = |days: i64| Some(crate::demo::at(-days, 23, 59));
    let mut essay = work(
        BIOLOGY,
        "demo-work-cells",
        "Cell division lab report",
        day(2),
    );
    essay.assignment.instructions = Some(
        "<p>Describe the stages you saw under the microscope.</p><ul><li>One labelled drawing per \
         stage</li><li>Name at least <strong>two</strong> sources of error</li></ul>"
            .to_owned(),
    );
    essay.assignment.instructions_html = true;
    essay.assignment.max_points = Some(20.);
    essay.assignment.categories = vec!["Lab work".to_owned()];
    essay.assignment.resources = vec![
        file(
            "demo-sheet",
            ResourceKind::PowerPoint,
            "Microscope basics.pptx",
            false,
        ),
        file(
            "demo-template",
            ResourceKind::Word,
            "Lab report template.docx",
            true,
        ),
    ];
    if let Some(own) = &mut essay.submission {
        own.resources = vec![file(
            "demo-copy",
            ResourceKind::Word,
            "Lab report template.docx",
            false,
        )];
    }

    let mut reading = work(
        HISTORY,
        "demo-work-letters",
        "Letters from the harbour",
        day(6),
    );
    reading.assignment.instructions = Some("Read both letters and note three questions.".into());
    reading.assignment.resources = vec![EduResource {
        id: "demo-link".to_owned(),
        kind: ResourceKind::Link,
        name: "City archive".to_owned(),
        file_url: None,
        link: Some("https://example.org/archive".to_owned()),
        student_copy: false,
    }];

    let undated = work(MATHS, "demo-work-puzzle", "Puzzle of the month", None);

    let mut revision = work(
        HISTORY,
        "demo-work-timeline",
        "Timeline of the canal",
        day(-6),
    );
    if let Some(own) = &mut revision.submission {
        own.status = SubmissionStatus::Reassigned;
        own.returned_at = Some(now - Days::hours(5));
        own.resources = vec![file(
            "demo-timeline",
            ResourceKind::PowerPoint,
            "Timeline.pptx",
            false,
        )];
        own.feedback = Some("Good start. Add the years to the last three events.".to_owned());
    }

    let mut late = work(
        MATHS,
        "demo-work-fractions",
        "Fractions worksheet 4",
        day(-2),
    );
    late.assignment.max_points = Some(10.);
    late.assignment.categories = vec!["Homework".to_owned()];
    let mut closed = work(BIOLOGY, "demo-work-leaves", "Leaf collection", day(-20));
    closed.assignment.closes_at = day(-15);

    let mut turned_in = work(BIOLOGY, "demo-work-enzymes", "Enzyme questions", day(-3));
    if let Some(own) = &mut turned_in.submission {
        own.status = SubmissionStatus::Submitted;
        own.submitted_at = Some(crate::demo::at(1, 17, 42));
        own.resources = vec![file(
            "demo-enzymes",
            ResourceKind::Word,
            "Enzymes.docx",
            false,
        )];
        own.submitted_resources = own.resources.clone();
    }

    let mut graded = work(MATHS, "demo-work-angles", "Angles in triangles", day(-9));
    graded.assignment.max_points = Some(25.);
    if let Some(own) = &mut graded.submission {
        own.status = SubmissionStatus::Returned;
        own.submitted_at = Some(crate::demo::at(10, 16, 5));
        own.returned_at = Some(crate::demo::at(6, 8, 30));
        own.resources = vec![file("demo-angles", ResourceKind::File, "Angles.pdf", false)];
        own.submitted_resources = own.resources.clone();
        own.points = Some(22.5);
        own.feedback = Some("Clear steps. Check the rounding in question 6.".to_owned());
    }

    let mut excused = work(HISTORY, "demo-work-museum", "Museum visit notes", day(-12));
    if let Some(own) = &mut excused.submission {
        own.status = SubmissionStatus::Excused;
        own.returned_at = Some(crate::demo::at(11, 9, 0));
    }

    vec![
        essay, reading, undated, revision, late, closed, turned_in, graded, excused,
    ]
}

fn not_found() -> Error {
    Error::Graph(graph::Error::Session(session::Error::api(
        404,
        "demo",
        serde_json::Value::Null,
    )))
}

impl DemoSchool {
    pub fn new(now: DateTime<Utc>) -> Self {
        DemoSchool {
            items: Mutex::new(demo_work(now)),
            added: Mutex::new(0),
        }
    }

    fn own<T>(&self, path: &SubmissionPath, read: impl FnOnce(&mut Submission) -> T) -> Result<T> {
        let mut items = self.items.lock().expect("demo school");
        items
            .iter_mut()
            .find(|item| item.assignment.id == path.assignment_id)
            .and_then(|item| item.submission.as_mut())
            .map(read)
            .ok_or_else(not_found)
    }

    async fn answer_time(&self) {
        tokio::time::sleep(ANSWER_TIME).await;
    }
}

impl WorkRemote for DemoSchool {
    async fn classes(&self) -> Result<Vec<EduClass>> {
        let class = |id: &str, name: &str| EduClass {
            id: id.to_owned(),
            name: name.to_owned(),
        };
        Ok(vec![
            class(BIOLOGY, "Biology 9B"),
            class(HISTORY, "History 9B"),
            class(MATHS, "Mathematics 9B"),
        ])
    }

    async fn assignments(&self, class_id: &str) -> Result<Vec<Assignment>> {
        let items = self.items.lock().expect("demo school");
        Ok(items
            .iter()
            .filter(|item| item.assignment.class_id == class_id)
            .map(|item| item.assignment.clone())
            .collect())
    }

    async fn assignment(&self, _: &str, assignment_id: &str) -> Result<Assignment> {
        let items = self.items.lock().expect("demo school");
        items
            .iter()
            .find(|item| item.assignment.id == assignment_id)
            .map(|item| item.assignment.clone())
            .ok_or_else(not_found)
    }

    async fn submissions(
        &self,
        _: &str,
        assignment_ids: &[String],
    ) -> Result<Vec<Result<Vec<Submission>>>> {
        let items = self.items.lock().expect("demo school");
        Ok(assignment_ids
            .iter()
            .map(|id| {
                let item = items.iter().find(|item| item.assignment.id == *id);
                Ok(item
                    .and_then(|item| item.submission.clone())
                    .into_iter()
                    .collect())
            })
            .collect())
    }

    async fn submission(&self, path: &SubmissionPath) -> Result<Submission> {
        self.own(path, |own| own.clone())
    }

    async fn set_up_folder(&self, path: &SubmissionPath) -> Result<String> {
        self.own(path, |own| {
            own.resources_folder_url = Some(FOLDER.to_owned());
        })?;
        Ok(FOLDER.to_owned())
    }

    async fn upload(
        &self,
        folder: DriveFolder,
        name: &str,
        _: &[u8],
        progress: &(dyn Fn(u8) + Send + Sync),
    ) -> Result<UploadedFile> {
        for percent in (0..=100).step_by(20) {
            progress(percent);
            self.answer_time().await;
        }
        let number = {
            let mut added = self.added.lock().expect("demo school");
            *added += 1;
            *added
        };
        Ok(UploadedFile {
            drive_id: folder.drive_id,
            item_id: format!("demo-upload-{number}"),
            name: name.to_owned(),
            web_url: String::new(),
            web_dav_url: None,
            etag: String::new(),
            home_drive: false,
        })
    }

    async fn delete_upload(&self, _: &UploadedFile) -> Result<()> {
        Ok(())
    }

    async fn add_resource(&self, path: &SubmissionPath, resource: &NewResource) -> Result<()> {
        self.answer_time().await;
        let number = {
            let mut added = self.added.lock().expect("demo school");
            *added += 1;
            *added
        };
        let id = format!("demo-added-{number}");
        let added = match resource {
            NewResource::File { name, file_url } => EduResource {
                file_url: Some(file_url.clone()),
                ..file(&id, ResourceKind::File, name, false)
            },
            NewResource::Link { name, url } => EduResource {
                kind: ResourceKind::Link,
                file_url: None,
                link: Some(url.clone()),
                ..file(&id, ResourceKind::Link, name, false)
            },
        };
        self.own(path, |own| own.resources.push(added))
    }

    async fn remove_resource(&self, path: &SubmissionPath, resource_id: &str) -> Result<()> {
        self.answer_time().await;
        self.own(path, |own| {
            own.resources.retain(|resource| resource.id != resource_id)
        })
    }

    async fn submit(&self, path: &SubmissionPath) -> Result<()> {
        self.answer_time().await;
        self.own(path, |own| {
            own.status = SubmissionStatus::Submitted;
            own.submitted_at = Some(Utc::now());
            own.submitted_resources = own.resources.clone();
        })
    }

    async fn unsubmit(&self, path: &SubmissionPath) -> Result<()> {
        self.answer_time().await;
        self.own(path, |own| {
            own.status = SubmissionStatus::Working;
            own.submitted_at = None;
        })
    }
}
