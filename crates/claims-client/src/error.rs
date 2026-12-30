//! The refusals of the proxy. Each variant is one answer that the proxy gives instead of forwarding a push.

use axum::http::StatusCode;

/// Why a push is refused, or why the proxy cannot decide. Each text says what happened and what to do.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Reason {
    #[error("MergeFloor Claims does not answer, so this push was stopped. Try again in a minute.")]
    Down,
    #[error(
        "MergeFloor Claims does not answer, so this push was stopped. Try again in a minute. It is not known yet if this repo uses pull request claims."
    )]
    DownUnknown,
    #[error(
        "The login key of MergeFloor Claims is missing or was refused. Run `mergefloor login`. This repo uses pull request claims."
    )]
    Login,
    #[error(
        "The login key of MergeFloor Claims is missing or was refused. Run `mergefloor login`. It is not known yet if this repo uses pull request claims."
    )]
    LoginUnknown,
    /// The message of the claims service, as it is.
    #[error("{0}")]
    Service(String),
}

/// One refusal or one failure on the way to GitHub. Each text says what is wrong and what is expected.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The Host header must be 127.0.0.1:{0}. Run `mergefloor proxy install` again.")]
    Host(u16),
    #[error("Requests from a browser are not accepted. Run `git push` in a terminal.")]
    Origin,
    #[error(
        "Only git push over HTTP is accepted: GET /owner/repo.git/info/refs?service=git-receive-pack and POST /owner/repo.git/git-receive-pack"
    )]
    Route,
    #[error("The proxy key is missing or wrong. Run `mergefloor proxy install` again.")]
    Key,
    #[error("A compressed push is not accepted, send it without Content-Encoding")]
    Encoding,
    #[error("The list of branches and tags of the push is over the 1 MiB limit. Push fewer of them at a time.")]
    TooLarge,
    #[error("The push request ended before the end of its list of branches and tags. Run the push again.")]
    Incomplete,
    #[error(
        "The proxy could not read the list of branches and tags of the push, so nothing went to GitHub. Run the push again. If it fails again, report it at https://github.com/mergefloor/mergefloor/issues."
    )]
    Malformed,
    #[error("A signed push is not accepted, so nothing went to GitHub. Run the push again with `--no-signed`.")]
    Certificate,
    #[error(
        "The name of a branch or tag in the push is not UTF-8 text, so nothing went to GitHub. Rename it, then run the push again."
    )]
    RefName,
    #[error(
        "The claim token in the X-Claim header is not plain text, so nothing went to GitHub. Claim the pull request again with `mergefloor claim`."
    )]
    ClaimToken,
    #[error("The push request body could not be read: {}. Run the push again.", .0.with_cause())]
    Body(#[source] axum::Error),
    #[error(
        "The repo path must be owner/repo, with only letters, digits, '-', '_' and '.', and no '.' or '..' as a name. Correct the remote URL with `git remote set-url`."
    )]
    Path,
    #[error("GitHub refused the login of the proxy. Run `gh auth login`, then `mergefloor proxy install` again.")]
    Login,
    #[error("GitHub does not answer: {}. Run the push again.", .0.with_cause())]
    Unreachable(#[source] reqwest::Error),
    #[error("The answer of GitHub stopped: {}. The push may be complete. Run `git fetch`, then push again if it is not.", .0.with_cause())]
    Answer(#[source] reqwest::Error),
    #[error("The push was refused: {0}")]
    Refused(Reason),
    #[error(
        "Cannot bind 127.0.0.1:{port}: {}. Stop the program that uses the port, then start the proxy again.",
        .source.with_cause()
    )]
    Bind { port: u16, source: std::io::Error },
}

impl Error {
    /// The status of a plain HTTP answer: every GET, every request refused before the push route, and a push whose
    /// client cannot read a git packet. All other pushes get status 200 and the text in a git packet, because git
    /// does not show the body of a failed POST. See `remote_error` and `refusal` in `proxy.rs`.
    pub(crate) fn status(&self) -> StatusCode {
        match self {
            Self::Host(_)
            | Self::Origin
            | Self::Route
            | Self::Key
            | Self::Encoding
            | Self::Login
            | Self::Refused(_) => StatusCode::FORBIDDEN,
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::Incomplete
            | Self::Malformed
            | Self::Certificate
            | Self::RefName
            | Self::ClaimToken
            | Self::Body(_)
            | Self::Path => StatusCode::BAD_REQUEST,
            Self::Unreachable(_) | Self::Answer(_) | Self::Bind { .. } => StatusCode::BAD_GATEWAY,
        }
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
