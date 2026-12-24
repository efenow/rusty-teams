//! Class work of a student: reading it, adding files, turning it in and undoing that.
//!
//! The rule behind every write here: the server's submission, read again after the write, is the
//! only proof of what happened. An accepted request is not one, and neither is a timeout.

mod problem;
mod rules;

use std::time::Duration;

use chatsvc::education::Education;
pub use chatsvc::education::{
    Assignment, AssignmentStatus, EduClass, EduResource, NewResource, ResourceKind, Submission,
    SubmissionPath, SubmissionStatus,
};
use chrono::{DateTime, Utc};
use graph::{DriveFolder, Graph, UploadDestination, UploadedFile};
use serde::{Deserialize, Serialize};

pub use problem::WorkProblem;
use problem::may_have_been_done;
pub use rules::{TurnInKind, WorkLabel, WorkState, WorkTab, sort_tab, work_state};

use crate::error::Result;

/// Teams' documented limit of resources on one submission.
pub const MAX_WORK_RESOURCES: usize = 10;
/// The service can answer with the old state for a moment after it accepted a change.
#[cfg(not(test))]
const CHECK_PAUSES: [Duration; 4] = [
    Duration::ZERO,
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];
#[cfg(test)]
const CHECK_PAUSES: [Duration; 4] = [Duration::ZERO; 4];

#[allow(async_fn_in_trait)]
pub trait WorkRemote {
    async fn classes(&self) -> Result<Vec<EduClass>>;
    async fn assignments(&self, class_id: &str) -> Result<Vec<Assignment>>;
    async fn assignment(&self, class_id: &str, assignment_id: &str) -> Result<Assignment>;
    async fn own_submissions(
        &self,
        class_id: &str,
        assignment_ids: &[String],
    ) -> Result<Vec<Result<Option<Submission>>>>;
    async fn submission(&self, path: &SubmissionPath) -> Result<Submission>;
    async fn set_up_folder(&self, path: &SubmissionPath) -> Result<String>;
    async fn upload(
        &self,
        folder: DriveFolder,
        name: &str,
        bytes: &[u8],
        progress: &(dyn Fn(u8) + Send + Sync),
    ) -> Result<UploadedFile>;
    async fn delete_upload(&self, file: &UploadedFile) -> Result<()>;
    async fn add_resource(&self, path: &SubmissionPath, resource: &NewResource) -> Result<()>;
    async fn remove_resource(&self, path: &SubmissionPath, resource_id: &str) -> Result<()>;
    async fn submit(&self, path: &SubmissionPath) -> Result<()>;
    async fn unsubmit(&self, path: &SubmissionPath) -> Result<()>;
}

impl WorkRemote for Graph {
    async fn classes(&self) -> Result<Vec<EduClass>> {
        Ok(Education::new(self.session()).classes().await?)
    }

    async fn assignments(&self, class_id: &str) -> Result<Vec<Assignment>> {
        Ok(Education::new(self.session()).assignments(class_id).await?)
    }

    async fn assignment(&self, class_id: &str, assignment_id: &str) -> Result<Assignment> {
        let client = Education::new(self.session());
        Ok(client.assignment(class_id, assignment_id).await?)
    }

    async fn own_submissions(
        &self,
        class_id: &str,
        assignment_ids: &[String],
    ) -> Result<Vec<Result<Option<Submission>>>> {
        let client = Education::new(self.session());
        let read = client.own_submissions(class_id, assignment_ids).await?;
        Ok(read.into_iter().map(|submission| Ok(submission?)).collect())
    }

    async fn submission(&self, path: &SubmissionPath) -> Result<Submission> {
        Ok(Education::new(self.session()).submission(path).await?)
    }

    async fn set_up_folder(&self, path: &SubmissionPath) -> Result<String> {
        Ok(Education::new(self.session()).set_up_folder(path).await?)
    }

    async fn upload(
        &self,
        folder: DriveFolder,
        name: &str,
        bytes: &[u8],
        progress: &(dyn Fn(u8) + Send + Sync),
    ) -> Result<UploadedFile> {
        let destination = UploadDestination::Folder(folder);
        Ok(self
            .upload_file(&destination, name, bytes, progress)
            .await?)
    }

    async fn delete_upload(&self, file: &UploadedFile) -> Result<()> {
        Ok(self.delete_uploaded(file).await?)
    }

    async fn add_resource(&self, path: &SubmissionPath, resource: &NewResource) -> Result<()> {
        let client = Education::new(self.session());
        Ok(client.add_resource(path, resource).await?)
    }

    async fn remove_resource(&self, path: &SubmissionPath, resource_id: &str) -> Result<()> {
        let client = Education::new(self.session());
        Ok(client.remove_resource(path, resource_id).await?)
    }

    async fn submit(&self, path: &SubmissionPath) -> Result<()> {
        Ok(Education::new(self.session()).submit(path).await?)
    }

    async fn unsubmit(&self, path: &SubmissionPath) -> Result<()> {
        Ok(Education::new(self.session()).unsubmit(path).await?)
    }
}

/// One assignment with the student's own submission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkItem {
    pub assignment: Assignment,
    /// `None` when it could not be read. The list then shows no state instead of a wrong one.
    pub submission: Option<Submission>,
}

impl WorkItem {
    pub fn path(&self) -> Option<SubmissionPath> {
        Some(SubmissionPath {
            class_id: self.assignment.class_id.clone(),
            assignment_id: self.assignment.id.clone(),
            submission_id: self.submission.as_ref()?.id.clone(),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClassWork {
    pub classes: Vec<EduClass>,
    pub items: Vec<WorkItem>,
    /// Classes whose assignments could not be read.
    pub unread_classes: Vec<String>,
    pub loaded_at: Option<DateTime<Utc>>,
}

pub async fn load_class_work<R: WorkRemote>(remote: &R, now: DateTime<Utc>) -> Result<ClassWork> {
    let classes = remote.classes().await?;
    let mut work = ClassWork {
        loaded_at: Some(now),
        ..ClassWork::default()
    };
    for class in &classes {
        let assignments = match remote.assignments(&class.id).await {
            Ok(assignments) => assignments,
            Err(error) => {
                log::warn!(
                    "education: assignments of a class not read: {}",
                    status_of(&error)
                );
                work.unread_classes.push(class.id.clone());
                continue;
            }
        };
        let shown: Vec<Assignment> = assignments
            .into_iter()
            .filter(|assignment| assignment.status == AssignmentStatus::Assigned)
            .collect();
        let ids: Vec<String> = shown.iter().map(|item| item.id.clone()).collect();
        let submissions = if ids.is_empty() {
            Vec::new()
        } else {
            remote
                .own_submissions(&class.id, &ids)
                .await
                .unwrap_or_default()
        };
        let mut submissions = submissions.into_iter();
        for assignment in shown {
            work.items.push(WorkItem {
                assignment,
                submission: submissions.next().and_then(Result::ok).flatten(),
            });
        }
    }
    work.classes = classes;
    Ok(work)
}

/// The assignment with its files, and the submission as the server has it now.
pub async fn load_work_item<R: WorkRemote>(
    remote: &R,
    class_id: &str,
    assignment_id: &str,
) -> std::result::Result<WorkItem, WorkProblem> {
    let assignment = remote
        .assignment(class_id, assignment_id)
        .await
        .map_err(|error| WorkProblem::of(&error))?;
    let ids = [assignment_id.to_owned()];
    let submission = remote
        .own_submissions(class_id, &ids)
        .await
        .and_then(|mut read| read.pop().unwrap_or(Ok(None)))
        .map_err(|error| WorkProblem::of(&error))?;
    Ok(WorkItem {
        assignment,
        submission,
    })
}

fn status_of(error: &crate::error::Error) -> String {
    match problem::http_status(error) {
        Some(status) => format!("HTTP {status}"),
        None => "no answer".into(),
    }
}

fn numbered(name: &str, taken: &[EduResource]) -> String {
    let free = |candidate: &str| {
        !taken
            .iter()
            .any(|resource| resource.name.eq_ignore_ascii_case(candidate))
    };
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    std::iter::once(name.to_owned())
        .chain((1..).map(|number| format!("{stem} {number}{extension}")))
        .find(|candidate| free(candidate))
        .expect("the numbers do not end")
}

fn accepts_changes(submission: &Submission) -> std::result::Result<(), WorkProblem> {
    match submission.status {
        SubmissionStatus::Working | SubmissionStatus::Reassigned | SubmissionStatus::Returned => {
            Ok(())
        }
        SubmissionStatus::Submitted => Err(WorkProblem::AlreadyTurnedIn),
        SubmissionStatus::Excused | SubmissionStatus::Unknown => Err(WorkProblem::Changed),
    }
}

async fn read<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
) -> std::result::Result<Submission, WorkProblem> {
    remote
        .submission(path)
        .await
        .map_err(|error| WorkProblem::of(&error))
}

struct NotAttached {
    problem: WorkProblem,
    /// The server refused it, and the submission read afterwards does not hold it.
    certain: bool,
}

/// Attaches `resource`, and trusts only the submission read afterwards.
async fn attach<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    resource: &NewResource,
    is_new: impl Fn(&Submission) -> bool,
) -> std::result::Result<Submission, NotAttached> {
    let sent = remote.add_resource(path, resource).await;
    match check(remote, path, &is_new).await {
        Some(submission) if is_new(&submission) => Ok(submission),
        read => Err(match sent {
            Err(error) => NotAttached {
                problem: WorkProblem::of(&error),
                certain: read.is_some() && !may_have_been_done(&error),
            },
            Ok(()) => NotAttached {
                problem: WorkProblem::NotAttached,
                certain: false,
            },
        }),
    }
}

async fn editable<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
) -> std::result::Result<Submission, WorkProblem> {
    let submission = read(remote, path).await?;
    accepts_changes(&submission)?;
    if submission.resources.len() >= MAX_WORK_RESOURCES {
        return Err(WorkProblem::TooManyFiles);
    }
    Ok(submission)
}

/// Uploads a file into the submission's folder and attaches it. On an error the file is not
/// part of the submission.
pub async fn add_work_file<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    name: &str,
    bytes: &[u8],
    progress: &(dyn Fn(u8) + Send + Sync),
) -> std::result::Result<Submission, WorkProblem> {
    let submission = editable(remote, path).await?;
    let folder_url = match submission.resources_folder_url.clone() {
        Some(url) => url,
        None => remote
            .set_up_folder(path)
            .await
            .map_err(|error| WorkProblem::of(&error))?,
    };
    let folder = DriveFolder::from_item_url(&folder_url).ok_or(WorkProblem::NoFolder)?;
    let name = numbered(name, &submission.resources);
    let uploaded = remote
        .upload(folder, &name, bytes, progress)
        .await
        .map_err(|error| match WorkProblem::of(&error) {
            // The assignment was read a moment ago: this is the drive's upload session.
            WorkProblem::Deleted | WorkProblem::Refused(_) => WorkProblem::UploadFailed,
            problem => problem,
        })?;
    let file_url = uploaded.item_url();
    let resource = NewResource::File {
        name,
        file_url: file_url.clone(),
    };
    let known: Vec<String> = submission
        .resources
        .iter()
        .map(|resource| resource.id.clone())
        .collect();
    let same_file = |submission: &Submission| {
        submission.resources.iter().any(|resource| {
            !known.contains(&resource.id)
                && resource.file_url.as_deref().is_some_and(|url| {
                    DriveFolder::from_item_url(url)
                        .is_some_and(|item| item.item_id == uploaded.item_id)
                })
        })
    };
    let attached = attach(remote, path, &resource, same_file).await;
    // After a lost answer the upload stays: deleting it could empty a resource the server took.
    if let Err(NotAttached { certain: true, .. }) = &attached
        && remote.delete_upload(&uploaded).await.is_err()
    {
        log::warn!("education: an upload that was not attached stays in the folder");
    }
    attached.map_err(|error| error.problem)
}

pub async fn add_work_link<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    name: &str,
    url: &str,
) -> std::result::Result<Submission, WorkProblem> {
    let before = editable(remote, path).await?;
    let resource = NewResource::Link {
        name: name.to_owned(),
        url: url.to_owned(),
    };
    let count = before.resources.len();
    attach(remote, path, &resource, |after| {
        after.resources.len() > count
    })
    .await
    .map_err(|error| error.problem)
}

pub async fn remove_work<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    resource_id: &str,
) -> std::result::Result<Submission, WorkProblem> {
    let sent = remote.remove_resource(path, resource_id).await;
    let after = read(remote, path).await?;
    let gone = !after
        .resources
        .iter()
        .any(|resource| resource.id == resource_id);
    match sent {
        _ if gone => Ok(after),
        Err(error) => Err(WorkProblem::of(&error)),
        Ok(()) => Err(WorkProblem::NotRemoved),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TurnInResult {
    /// The server's submission reads as turned in. `missing` names files the student had
    /// attached that the server does not list as turned in.
    TurnedIn {
        submission: Submission,
        missing: Vec<String>,
    },
    /// The server's submission reads as not turned in, or nothing was sent.
    NotTurnedIn {
        problem: WorkProblem,
        submission: Option<Submission>,
    },
    /// The request went out, and the submission could not be read since.
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UndoResult {
    Undone(Submission),
    StillTurnedIn {
        problem: WorkProblem,
        submission: Option<Submission>,
    },
    Unknown,
}

fn missing_files(expected: &[EduResource], submission: &Submission) -> Vec<String> {
    let mut held: Vec<&str> = submission
        .submitted_resources
        .iter()
        .map(|resource| resource.name.as_str())
        .collect();
    expected
        .iter()
        .filter(
            |resource| match held.iter().position(|name| *name == resource.name) {
                Some(index) => {
                    held.swap_remove(index);
                    false
                }
                None => true,
            },
        )
        .map(|resource| resource.name.clone())
        .collect()
}

fn same_resources(shown: &[EduResource], held: &[EduResource]) -> bool {
    shown.len() == held.len()
        && shown
            .iter()
            .all(|resource| held.iter().any(|other| other.id == resource.id))
}

/// Reads the submission until `done` holds. `None` when it could not be read at all.
async fn check<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    done: impl Fn(&Submission) -> bool,
) -> Option<Submission> {
    let mut last = None;
    for pause in CHECK_PAUSES {
        tokio::time::sleep(pause).await;
        if let Ok(submission) = remote.submission(path).await {
            if done(&submission) {
                return Some(submission);
            }
            last = Some(submission);
        }
    }
    last
}

/// Turns the work in once. `shown` are the files on the student's screen: when the server
/// holds others, nothing is sent and the student looks again.
pub async fn turn_in<R: WorkRemote>(
    remote: &R,
    path: &SubmissionPath,
    shown: &[EduResource],
) -> TurnInResult {
    let refused = |problem, submission| TurnInResult::NotTurnedIn {
        problem,
        submission,
    };
    let assignment = match remote.assignment(&path.class_id, &path.assignment_id).await {
        Ok(assignment) => assignment,
        Err(error) => return refused(WorkProblem::of(&error), None),
    };
    let before = match read(remote, path).await {
        Ok(submission) => submission,
        Err(problem) => return refused(problem, None),
    };
    if before.status == SubmissionStatus::Submitted {
        // Turned in from another device, or by an earlier try whose answer got lost.
        let missing = missing_files(shown, &before);
        return TurnInResult::TurnedIn {
            submission: before,
            missing,
        };
    }
    if assignment.status != AssignmentStatus::Assigned {
        return refused(WorkProblem::Closed, Some(before));
    }
    if let Err(problem) = accepts_changes(&before) {
        return refused(problem, Some(before));
    }
    if !same_resources(shown, &before.resources) {
        return refused(WorkProblem::Changed, Some(before));
    }
    let sent = remote.submit(path).await;
    if let Err(error) = &sent
        && problem::not_sent(error)
    {
        return refused(WorkProblem::of(error), Some(before));
    }
    let is_in = |submission: &Submission| submission.status == SubmissionStatus::Submitted;
    match check(remote, path, is_in).await {
        Some(submission) if is_in(&submission) => {
            let missing = missing_files(shown, &submission);
            TurnInResult::TurnedIn {
                submission,
                missing,
            }
        }
        Some(submission) => refused(
            sent.err()
                .map_or(WorkProblem::NotConfirmed, |error| WorkProblem::of(&error)),
            Some(submission),
        ),
        None => TurnInResult::Unknown,
    }
}

pub async fn undo_turn_in<R: WorkRemote>(remote: &R, path: &SubmissionPath) -> UndoResult {
    let before = match read(remote, path).await {
        Ok(submission) => submission,
        Err(problem) => {
            return UndoResult::StillTurnedIn {
                problem,
                submission: None,
            };
        }
    };
    let is_open = |submission: &Submission| submission.status == SubmissionStatus::Working;
    if is_open(&before) {
        return UndoResult::Undone(before);
    }
    if before.status != SubmissionStatus::Submitted {
        return UndoResult::StillTurnedIn {
            problem: WorkProblem::Changed,
            submission: Some(before),
        };
    }
    let sent = remote.unsubmit(path).await;
    match check(remote, path, is_open).await {
        Some(submission) if is_open(&submission) => UndoResult::Undone(submission),
        Some(submission) => UndoResult::StillTurnedIn {
            problem: sent
                .err()
                .map_or(WorkProblem::NotConfirmed, |error| WorkProblem::of(&error)),
            submission: Some(submission),
        },
        None => UndoResult::Unknown,
    }
}

#[cfg(test)]
mod tests;
