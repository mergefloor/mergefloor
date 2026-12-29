//! The refusals of the proxy. Each variant is one answer that the proxy gives instead of forwarding a push.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

/// One refusal or one failure on the way to GitHub. Each text says what is wrong and what is expected.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the Host header must be 127.0.0.1:{0}")]
    Host(u16),
    #[error("requests from a browser are not accepted")]
    Origin,
    #[error(
        "only git push over HTTP is accepted: GET /owner/repo.git/info/refs?service=git-receive-pack and POST /owner/repo.git/git-receive-pack"
    )]
    Route,
    #[error("the proxy key is missing or wrong, run `mergefloor proxy install` again")]
    Key,
    #[error("a compressed push is not accepted, send it without Content-Encoding")]
    Encoding,
    #[error("the command list of the push is larger than the 1 MiB limit")]
    TooLarge,
    #[error("the push request is not complete")]
    Incomplete,
    #[error("the push request is not valid")]
    Malformed,
    #[error("the push request body could not be read: {}", .0.with_cause())]
    Body(#[source] axum::Error),
    #[error("the repo path must be owner/repo, with only letters, digits, '-', '_' and '.'")]
    Path,
    #[error("GitHub does not answer: {}", .0.with_cause())]
    Unreachable(#[source] reqwest::Error),
    #[error("the answer of GitHub stopped: {}", .0.with_cause())]
    Answer(#[source] reqwest::Error),
    #[error("the push was refused: {0}")]
    Refused(String),
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = match &self {
            Self::Host(_) | Self::Origin | Self::Route | Self::Key | Self::Encoding | Self::Refused(_) => {
                StatusCode::FORBIDDEN
            }
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::Incomplete | Self::Malformed | Self::Body(_) | Self::Path => StatusCode::BAD_REQUEST,
            Self::Unreachable(_) | Self::Answer(_) => StatusCode::BAD_GATEWAY,
        };
        (status, self.to_string()).into_response()
    }
}

/// The text of an error with its causes. The text of one error alone may not say why a request failed.
pub(crate) trait WithCause {
    fn with_cause(&self) -> String;
}

impl<E: std::error::Error> WithCause for E {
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
