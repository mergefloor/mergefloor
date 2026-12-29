//! The errors of the core. Each one has a text that a person can read.

use serde::Serialize;

/// The start of the text for a failure without its own text.
pub const FAILED: &str = "Something failed here.";

/// What a host writes to its log for a failed request. The person gets the same code.
#[derive(Debug, Serialize)]
pub struct Failure {
    pub event: &'static str,
    pub code: String,
    pub kind: &'static str,
    pub reason: String,
}

impl Failure {
    #[must_use]
    pub fn new(code: String, kind: &'static str, reason: String) -> Self {
        Self { event: "request_failed", code, kind, reason }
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
