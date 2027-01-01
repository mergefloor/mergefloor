//! The errors of the core. Each one has a text that a person can read.

use serde::Serialize;

/// The start of the text for a failure without its own text.
pub const FAILED: &str = "Something failed here.";
/// The page still works without these saved values, so each host shows the text as a notice.
pub const AREAS_NOT_READABLE: &str = "The saved areas are not readable, so the page shows none. Make the areas again";
pub const LIMITS_NOT_READABLE: &str =
    "The saved max values are not readable, so no siren turns on. Set the max values again";

/// What went wrong. The logs and the pages of all hosts use these names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The person can correct the request.
    Refused,
    GitHub,
    FreeLimit,
    NotSaved,
    AreasNotReadable,
    LimitsNotReadable,
    Failed,
}

impl Kind {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Refused => "refused",
            Self::GitHub => "github",
            Self::FreeLimit => "limit",
            Self::NotSaved => "not_saved",
            Self::AreasNotReadable => "areas_not_readable",
            Self::LimitsNotReadable => "limits_not_readable",
            Self::Failed => "failed",
        }
    }
}

/// What a host writes to its log for a request without a good answer. The person gets the same code.
#[derive(Debug, Serialize)]
pub struct Failure {
    pub event: &'static str,
    pub code: String,
    pub kind: &'static str,
    pub reason: String,
}

impl Failure {
    #[must_use]
    pub fn new(code: String, kind: Kind, reason: String) -> Self {
        let event = if kind == Kind::Refused { "request_refused" } else { "request_failed" };
        Self { event, code, kind: kind.name(), reason }
    }

    /// The text for the person.
    #[must_use]
    pub fn tell(&self, text: &str) -> String {
        format!("{}. Code: {}", text.trim_end_matches('.'), self.code)
    }
}

/// Why a span is not valid.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpanError {
    #[error("Unknown window {0}")]
    UnknownWindow(String),
    #[error("The time span is not valid")]
    NotValid,
    #[error("The time span must be 5 minutes or longer, and the start must be before the end")]
    TooShort,
    #[error("The start can be one year ago at most")]
    TooOld,
}

/// Why a request of the page is not valid.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    #[error(transparent)]
    Span(#[from] SpanError),
    #[error("Bad stale value")]
    Stale,
}

/// Why the areas of a person are not valid.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AreaError {
    #[error("Send a list of areas")]
    NoList,
    #[error("Use at most {0} areas")]
    TooMany(usize),
    #[error("Each area needs a name of 1 to {0} characters, without a comma")]
    Name(usize),
    #[error("The name {0} is not available. Use a different name")]
    NameTaken(String),
    #[error("{area}: use at most {count} patterns of {length} characters")]
    TooManyPatterns { area: String, count: usize, length: usize },
    #[error("{0}: use owner/repo, owner/name-* or topic:name")]
    NoPattern(String),
    #[error("{area}: use owner/repo, owner/name-* or topic:name, not {pattern}")]
    WrongPattern { area: String, pattern: String },
}

/// Why the limits of a person are not valid.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LimitError {
    #[error("The request has no object with max values. Send an object with a path and a number for each max value")]
    NoMap,
    #[error("{0} cannot have a max value")]
    UnknownPath(String),
    #[error("The max value of {0} must be a number of 0 or more")]
    NoNumber(String),
}

/// Why a saved value is not readable.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("The saved value is not JSON")]
    NoJson,
    #[error("The saved value has a wrong format: {0}")]
    Format(#[from] serde_json::Error),
}
