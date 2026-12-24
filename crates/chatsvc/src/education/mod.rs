//! The Teams Assignments service. It answers Graph's education paths, but accepts the token
//! Teams web gets for the Assignments app; Teams' Graph token has no `EduAssignments` scope.

mod models;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use session::{ApiResponse, Method, Request, Scope, Session};

pub use models::{
    Assignment, AssignmentStatus, EduClass, EduResource, NewResource, ResourceKind, Submission,
    SubmissionStatus,
};
use models::{new_resource_body, parse_assignment, parse_class, parse_submission};

use crate::error::{Error, Result};

const BASE: &str = "https://assignments.onenote.com/api/v1.0/edu";
const AUDIENCE: &str = "api://8f348934-64be-4bb2-bc16-c54c96789f43";
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_');
const ASSIGNMENT_PARTS: &str = "$expand=resources,categories";
const SUBMISSION_PARTS: &str = "$expand=outcomes,resources,submittedResources";
/// More pages than any class fills. It stops a next link that points at itself.
const MAX_PAGES: usize = 40;

/// Without it the service reports `reassigned` and `excused` as `returned`.
const ALL_STATES: (&str, &str) = ("Prefer", "include-unknown-enum-members");

pub trait EducationTransport: Send + Sync {
    fn send(
        &self,
        requests: Vec<Request>,
    ) -> impl std::future::Future<Output = Result<Vec<ApiResponse>>> + Send;
}

pub struct SessionTransport(Session);

impl EducationTransport for SessionTransport {
    async fn send(&self, requests: Vec<Request>) -> Result<Vec<ApiResponse>> {
        let scope = Scope::new(AUDIENCE, ".default");
        Ok(self.0.batch(&requests, &scope).await?)
    }
}

/// Where one student's work on one assignment lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmissionPath {
    pub class_id: String,
    pub assignment_id: String,
    pub submission_id: String,
}

pub struct Education<T: EducationTransport = SessionTransport> {
    transport: T,
}

impl Education<SessionTransport> {
    pub fn new(session: &Session) -> Self {
        Education {
            transport: SessionTransport(session.clone()),
        }
    }
}

fn segment(id: &str) -> String {
    utf8_percent_encode(id, SEGMENT).to_string()
}

fn class_url(class_id: &str) -> String {
    format!("{BASE}/classes/{}", segment(class_id))
}

fn assignment_url(class_id: &str, assignment_id: &str) -> String {
    format!(
        "{}/assignments/{}",
        class_url(class_id),
        segment(assignment_id)
    )
}

fn submission_url(path: &SubmissionPath) -> String {
    format!(
        "{}/submissions/{}",
        assignment_url(&path.class_id, &path.assignment_id),
        segment(&path.submission_id)
    )
}

fn get(url: String) -> Request {
    let mut request = Request::get(url);
    request
        .headers
        .push((ALL_STATES.0.to_owned(), ALL_STATES.1.to_owned()));
    request
}

fn post(url: String, body: Value) -> Request {
    let mut request = Request::with_body(Method::Post, url, body);
    request
        .headers
        .push((ALL_STATES.0.to_owned(), ALL_STATES.1.to_owned()));
    request
}

/// The next page of `url`. Only the query of the answer's link is used: the token must never
/// follow a link to another host.
fn next_page(url: &str, body: &Value) -> Option<String> {
    let link = body.get("@odata.nextLink")?.as_str()?;
    let query = link.split_once('?')?.1;
    Some(format!("{}?{query}", url.split('?').next()?))
}

fn succeeded(url: &str, answer: ApiResponse) -> Result<Value> {
    if answer.is_success() {
        Ok(answer.body)
    } else {
        Err(session::Error::api(answer.status, url, answer.body).into())
    }
}

fn unexpected(what: &str) -> Error {
    Error::UnexpectedAnswer(format!("no {what} in the answer"))
}

impl<T: EducationTransport> Education<T> {
    pub fn with_transport(transport: T) -> Self {
        Education { transport }
    }

    async fn one(&self, request: Request) -> Result<Value> {
        let url = request.url.clone();
        let answer = self.transport.send(vec![request]).await?.into_iter().next();
        succeeded(&url, answer.ok_or_else(|| unexpected("response"))?)
    }

    async fn all(&self, url: String) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        let mut next = Some(url);
        for _ in 0..MAX_PAGES {
            let Some(url) = next.take() else {
                return Ok(items);
            };
            let body = self.one(get(url.clone())).await?;
            let page = body.get("value").and_then(Value::as_array);
            items.extend(page.ok_or_else(|| unexpected("list"))?.iter().cloned());
            next = next_page(&url, &body);
        }
        match next {
            None => Ok(items),
            Some(_) => Err(Error::UnexpectedAnswer("the list does not end".into())),
        }
    }

    pub async fn classes(&self) -> Result<Vec<EduClass>> {
        let classes = self.all(format!("{BASE}/me/classes")).await?;
        Ok(classes.iter().filter_map(parse_class).collect())
    }

    /// A student only sees assignments given to them.
    pub async fn assignments(&self, class_id: &str) -> Result<Vec<Assignment>> {
        let url = format!("{}/assignments", class_url(class_id));
        let items = match self.all(format!("{url}?{ASSIGNMENT_PARTS}")).await {
            // The parts only save requests later: a service that refuses them still lists.
            Err(Error::Session(session::Error::Api {
                status: 400 | 501, ..
            })) => self.all(url).await?,
            read => read?,
        };
        Ok(items
            .iter()
            .filter_map(|item| parse_assignment(class_id, item))
            .collect())
    }

    pub async fn assignment(&self, class_id: &str, assignment_id: &str) -> Result<Assignment> {
        let url = assignment_url(class_id, assignment_id);
        let body = match self.one(get(format!("{url}?{ASSIGNMENT_PARTS}"))).await {
            // The tags are the part that may be refused. The files have to come along.
            Err(Error::Session(session::Error::Api {
                status: 400 | 501, ..
            })) => self.one(get(format!("{url}?$expand=resources"))).await?,
            read => read?,
        };
        parse_assignment(class_id, &body).ok_or_else(|| unexpected("assignment"))
    }

    /// The submissions of each assignment the account may see, in the given order: a student's
    /// own, or everybody's for an owner of the class. One that could not be read is an error in
    /// its place, never a guess.
    pub async fn submissions(
        &self,
        class_id: &str,
        assignment_ids: &[String],
    ) -> Result<Vec<Result<Vec<Submission>>>> {
        let requests: Vec<Request> = assignment_ids
            .iter()
            .map(|id| {
                get(format!(
                    "{}/submissions?{SUBMISSION_PARTS}",
                    assignment_url(class_id, id)
                ))
            })
            .collect();
        let urls: Vec<String> = requests.iter().map(|request| request.url.clone()).collect();
        let answers = self.transport.send(requests).await?;
        if answers.len() != urls.len() {
            return Err(unexpected("answer for every submission"));
        }
        Ok(urls
            .iter()
            .zip(answers)
            .map(|(url, answer)| {
                let body = succeeded(url, answer)?;
                let items = body.get("value").and_then(Value::as_array);
                Ok(items
                    .ok_or_else(|| unexpected("list"))?
                    .iter()
                    .filter_map(parse_submission)
                    .collect())
            })
            .collect())
    }

    pub async fn submission(&self, path: &SubmissionPath) -> Result<Submission> {
        let url = format!("{}?{SUBMISSION_PARTS}", submission_url(path));
        let body = self.one(get(url)).await?;
        parse_submission(&body).ok_or_else(|| unexpected("submission"))
    }

    /// Creates the drive folder a student's files must sit in and returns its URL.
    pub async fn set_up_folder(&self, path: &SubmissionPath) -> Result<String> {
        let url = format!("{}/setUpResourcesFolder", submission_url(path));
        let body = self.one(post(url, json!({}))).await?;
        parse_submission(&body)
            .and_then(|submission| submission.resources_folder_url)
            .ok_or_else(|| unexpected("submission folder"))
    }

    pub async fn add_resource(&self, path: &SubmissionPath, resource: &NewResource) -> Result<()> {
        let url = format!("{}/resources", submission_url(path));
        self.one(post(url, new_resource_body(resource))).await?;
        Ok(())
    }

    pub async fn remove_resource(&self, path: &SubmissionPath, resource_id: &str) -> Result<()> {
        let url = format!(
            "{}/resources/{}",
            submission_url(path),
            segment(resource_id)
        );
        self.one(Request::delete(url)).await?;
        Ok(())
    }

    /// An `Ok` means the service accepted the request. Only reading the submission again
    /// tells whether the work is turned in.
    pub async fn submit(&self, path: &SubmissionPath) -> Result<()> {
        let url = format!("{}/submit", submission_url(path));
        self.one(post(url, json!({}))).await?;
        Ok(())
    }

    pub async fn unsubmit(&self, path: &SubmissionPath) -> Result<()> {
        let url = format!("{}/unsubmit", submission_url(path));
        self.one(post(url, json!({}))).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
