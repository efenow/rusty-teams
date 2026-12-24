use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The service names its types in its own namespace, Graph in `microsoft.graph`. Reading
/// matches on the last segment only; writing sends the service's own prefix.
const TYPE_PREFIX: &str = "#microsoft.education.assignments.api.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EduClass {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssignmentStatus {
    Draft,
    Scheduled,
    Published,
    Assigned,
    Inactive,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubmissionStatus {
    Working,
    Submitted,
    Returned,
    Reassigned,
    Excused,
    /// A state this version does not know. It never counts as turned in.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResourceKind {
    File,
    Word,
    Excel,
    PowerPoint,
    Media,
    Link,
    /// A quiz, a Class Notebook page or another app's item: only Teams web can open it.
    App,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EduResource {
    pub id: String,
    pub kind: ResourceKind,
    pub name: String,
    /// Graph drive item URL of a file.
    pub file_url: Option<String>,
    pub link: Option<String>,
    /// A teacher file each student gets an own copy of.
    pub student_copy: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Assignment {
    pub id: String,
    pub class_id: String,
    pub title: String,
    pub status: AssignmentStatus,
    pub instructions: Option<String>,
    pub instructions_html: bool,
    pub assigned_at: Option<DateTime<Utc>>,
    pub due_at: Option<DateTime<Utc>>,
    pub closes_at: Option<DateTime<Utc>>,
    pub allows_late: bool,
    pub students_can_add: bool,
    pub max_points: Option<f64>,
    pub web_url: Option<String>,
    /// The teacher's tags, e.g. the subject.
    #[serde(default)]
    pub categories: Vec<String>,
    pub resources: Vec<EduResource>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Submission {
    pub id: String,
    /// The one student it belongs to. `None` for a group, or when the service does not say.
    pub owner_id: Option<String>,
    pub status: SubmissionStatus,
    pub group: bool,
    pub submitted_at: Option<DateTime<Utc>>,
    pub returned_at: Option<DateTime<Utc>>,
    pub resources_folder_url: Option<String>,
    pub resources: Vec<EduResource>,
    pub submitted_resources: Vec<EduResource>,
    /// Only what the teacher returned. The service also lists empty and unpublished outcomes.
    pub feedback: Option<String>,
    #[serde(default)]
    pub feedback_html: bool,
    pub points: Option<f64>,
}

/// What a student adds to a submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewResource {
    File { name: String, file_url: String },
    Link { name: String, url: String },
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)?
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

fn time(value: &Value, key: &str) -> Option<DateTime<Utc>> {
    let time = DateTime::parse_from_rfc3339(value.get(key)?.as_str()?).ok()?;
    let time = time.with_timezone(&Utc);
    // .NET's zero date stands for "not set".
    (time.timestamp() > 0).then_some(time)
}

fn type_name(value: &Value) -> &str {
    let name = value.get("@odata.type").and_then(Value::as_str);
    name.and_then(|name| name.rsplit('.').next())
        .unwrap_or_default()
}

fn list(value: &Value, key: &str) -> impl Iterator<Item = Value> {
    let items = value.get(key).and_then(Value::as_array).cloned();
    items.unwrap_or_default().into_iter()
}

pub fn parse_class(value: &Value) -> Option<EduClass> {
    Some(EduClass {
        id: text(value, "id")?,
        name: text(value, "displayName").unwrap_or_default(),
    })
}

fn parse_resource(value: &Value) -> Option<EduResource> {
    let resource = value.get("resource")?;
    let kind = match type_name(resource) {
        "educationFileResource" => ResourceKind::File,
        "educationWordResource" => ResourceKind::Word,
        "educationExcelResource" => ResourceKind::Excel,
        "educationPowerPointResource" => ResourceKind::PowerPoint,
        "educationMediaResource" => ResourceKind::Media,
        "educationLinkResource" => ResourceKind::Link,
        _ => ResourceKind::App,
    };
    let link = text(resource, "link");
    Some(EduResource {
        id: text(value, "id")?,
        kind,
        name: text(resource, "displayName")
            .or_else(|| link.clone())
            .unwrap_or_default(),
        file_url: text(resource, "fileUrl"),
        link,
        student_copy: value.get("distributeForStudentWork") == Some(&Value::Bool(true)),
    })
}

pub fn parse_assignment(class_id: &str, value: &Value) -> Option<Assignment> {
    let instructions = value.get("instructions");
    let flag =
        |key: &str, default: bool| value.get(key).and_then(Value::as_bool).unwrap_or(default);
    Some(Assignment {
        id: text(value, "id")?,
        class_id: text(value, "classId").unwrap_or_else(|| class_id.to_owned()),
        title: text(value, "displayName").unwrap_or_default(),
        status: match value.get("status").and_then(Value::as_str) {
            Some("draft") => AssignmentStatus::Draft,
            Some("scheduled") => AssignmentStatus::Scheduled,
            Some("published") => AssignmentStatus::Published,
            Some("assigned") => AssignmentStatus::Assigned,
            Some("inactive") => AssignmentStatus::Inactive,
            _ => AssignmentStatus::Unknown,
        },
        instructions: instructions.and_then(|body| text(body, "content")),
        instructions_html: instructions.is_some_and(is_html),
        assigned_at: time(value, "assignedDateTime"),
        due_at: time(value, "dueDateTime"),
        closes_at: time(value, "closeDateTime"),
        // The documented default. A wrong guess only offers a turn-in the server then refuses.
        allows_late: flag("allowLateSubmissions", true),
        students_can_add: flag("allowStudentsToAddResourcesToSubmission", false),
        max_points: value.pointer("/grading/maxPoints").and_then(Value::as_f64),
        web_url: text(value, "webUrl"),
        categories: list(value, "categories")
            .filter_map(|category| text(&category, "displayName"))
            .collect(),
        resources: list(value, "resources")
            .filter_map(|item| parse_resource(&item))
            .collect(),
    })
}

fn is_html(body: &Value) -> bool {
    text(body, "contentType").is_some_and(|kind| kind.eq_ignore_ascii_case("html"))
}

pub fn parse_submission(value: &Value) -> Option<Submission> {
    let status = match value.get("status").and_then(Value::as_str) {
        Some("working") => SubmissionStatus::Working,
        Some("submitted") => SubmissionStatus::Submitted,
        Some("returned") => SubmissionStatus::Returned,
        Some("reassigned") => SubmissionStatus::Reassigned,
        Some("excused") => SubmissionStatus::Excused,
        _ => SubmissionStatus::Unknown,
    };
    let outcomes: Vec<Value> = list(value, "outcomes").collect();
    let outcome = |name: &str| outcomes.iter().find(|item| type_name(item) == name);
    let feedback = outcome("educationFeedbackOutcome")
        .and_then(|item| item.pointer("/publishedFeedback/text"));
    Some(Submission {
        id: text(value, "id")?,
        owner_id: value
            .get("recipient")
            .and_then(|recipient| text(recipient, "userId")),
        status,
        group: value
            .get("recipient")
            .is_some_and(|recipient| type_name(recipient).contains("Group")),
        submitted_at: time(value, "submittedDateTime"),
        returned_at: time(value, "reassignedDateTime")
            .into_iter()
            .chain(time(value, "returnedDateTime"))
            .max(),
        resources_folder_url: text(value, "resourcesFolderUrl"),
        resources: list(value, "resources")
            .filter_map(|item| parse_resource(&item))
            .collect(),
        submitted_resources: list(value, "submittedResources")
            .filter_map(|item| parse_resource(&item))
            .collect(),
        feedback: feedback.and_then(|body| text(body, "content")),
        feedback_html: feedback.is_some_and(is_html),
        points: outcome("educationPointsOutcome")
            .and_then(|item| item.pointer("/publishedPoints/points"))
            .and_then(Value::as_f64),
    })
}

fn file_type(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    match extension.unwrap_or_default().to_ascii_lowercase().as_str() {
        "docx" => "educationWordResource",
        "xlsx" => "educationExcelResource",
        "pptx" => "educationPowerPointResource",
        "png" | "jpg" | "jpeg" | "gif" | "mp4" | "mov" | "mp3" | "wav" => "educationMediaResource",
        _ => "educationFileResource",
    }
}

pub fn new_resource_body(resource: &NewResource) -> Value {
    match resource {
        NewResource::File { name, file_url } => json!({"resource": {
            "@odata.type": format!("{TYPE_PREFIX}{}", file_type(name)),
            "displayName": name,
            "fileUrl": file_url,
        }}),
        NewResource::Link { name, url } => json!({"resource": {
            "@odata.type": format!("{TYPE_PREFIX}educationLinkResource"),
            "displayName": name,
            "link": url,
        }}),
    }
}
