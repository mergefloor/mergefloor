use mergefloor_core::Millis;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// GitHub asked us to stop until a given time.
    #[error("GitHub rate limit. Next try at {}", jiff::Timestamp::from_millisecond(*until).unwrap_or_default())]
    RateLimited {
        until: Millis,
        /// One quota is empty. The app can then use the other one.
        is_one_quota: bool,
    },
    #[error("GitHub answered {status}: {message}")]
    Refused { status: u16, message: String },
    /// The query worked, but GitHub gave errors instead of data.
    #[error("GitHub answered: {0}")]
    Query(String),
    #[error("GitHub request failed: {}", .0.with_cause())]
    Request(#[from] reqwest::Error),
    #[error("GitHub answered with data that this version does not know: {0}")]
    Format(#[from] serde_json::Error),
}

/// The text of an error with its cause. The text of `reqwest` alone does not say why a request failed.
trait ErrorText {
    fn with_cause(&self) -> String;
}

impl ErrorText for reqwest::Error {
    fn with_cause(&self) -> String {
        let mut text = self.to_string();
        let mut source = std::error::Error::source(self);
        while let Some(cause) = source {
            text = format!("{text}: {cause}");
            source = cause.source();
        }
        text
    }
}
