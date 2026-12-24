//! The errors of the core. Each one has a text that a person can read.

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
