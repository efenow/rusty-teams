use session::Error as SessionError;

use crate::error::Error;

/// Why a change to a submission did not happen, for the student to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkProblem {
    /// No connection, or no answer in time.
    Offline,
    SignIn,
    /// The teacher no longer accepts work.
    Closed,
    /// The assignment is gone.
    Deleted,
    NoAccess,
    /// The file is open or checked out elsewhere.
    Locked,
    StorageFull,
    TooManyFiles,
    EmptyFile,
    AlreadyTurnedIn,
    /// The submission is not what the screen showed. It was read again.
    Changed,
    Busy,
    NoFolder,
    /// The upload broke off or its session expired.
    UploadFailed,
    NotAttached,
    NotRemoved,
    /// The request went out, and nothing tells whether the server took it.
    Unclear,
    /// The server took the request, but still shows the old state.
    NotConfirmed,
    Refused(Option<u16>),
}

fn session_error(error: &Error) -> Option<&SessionError> {
    match error {
        Error::Graph(graph::Error::Session(error)) => Some(error),
        _ => None,
    }
}

pub(super) fn http_status(error: &Error) -> Option<u16> {
    match session_error(error)? {
        SessionError::Api { status, .. } if *status > 0 => Some(*status),
        _ => None,
    }
}

/// The request may have reached the server although no answer says so.
pub(super) fn may_have_been_done(error: &Error) -> bool {
    match session_error(error) {
        Some(SessionError::Api { status, .. }) => *status == 0 || *status == 408 || *status >= 500,
        Some(SessionError::WriteInterrupted(_) | SessionError::Cdp(_)) => true,
        Some(_) => false,
        None => true,
    }
}

/// Failed before anything left the device: no browser, no tab or no token.
pub(super) fn not_sent(error: &Error) -> bool {
    matches!(
        session_error(error),
        Some(
            SessionError::NoBrowser { .. }
                | SessionError::NoAppTab
                | SessionError::LoginRequired(_)
                | SessionError::NoFreshToken { .. }
        )
    )
}

impl WorkProblem {
    pub fn of(error: &Error) -> Self {
        if let Error::Graph(graph::Error::EmptyUpload) = error {
            return WorkProblem::EmptyFile;
        }
        let Some(session) = session_error(error) else {
            return WorkProblem::Refused(None);
        };
        let SessionError::Api { status, body, .. } = session else {
            return match session {
                SessionError::LoginRequired(_) | SessionError::NoFreshToken { .. } => {
                    WorkProblem::SignIn
                }
                _ => WorkProblem::Offline,
            };
        };
        // Graph nests the service's own code in `innerError`.
        let details = body.to_string();
        if details.contains("assignmentHasBeenSubmitted") {
            // The service uses this code for "turned in" and for "no longer open" alike.
            return WorkProblem::Closed;
        }
        match status {
            507 => WorkProblem::StorageFull,
            0 | 408 | 500.. => WorkProblem::Offline,
            401 | 403 => WorkProblem::NoAccess,
            404 | 410 => WorkProblem::Deleted,
            409 | 412 => WorkProblem::Changed,
            423 => WorkProblem::Locked,
            429 => WorkProblem::Busy,
            _ if details.contains("quotaLimitReached") => WorkProblem::StorageFull,
            status => WorkProblem::Refused(Some(*status)),
        }
    }
}
