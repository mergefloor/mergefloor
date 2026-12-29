//! What a person sees when something fails.

use std::fmt::Display;

use axum::{
    Json,
    http::StatusCode,
    response::{Html, IntoResponse, Response},
};
use mergefloor_core::error::{FAILED, Failure, Kind};
use mergefloor_github::Error;
use serde_json::json;
use uuid::Uuid;
use worker::{console_error, console_warn};

const PAGE: &str = include_str!("../pages/problem.html");

pub type Result<T> = std::result::Result<T, Problem>;

#[derive(Debug)]
pub enum Problem {
    /// The person did something wrong. The text tells what.
    Refused(StatusCode, String),
    /// GitHub did not answer, or asked for a wait.
    GitHub(String),
    /// Cloudflare stops all Durable Objects when the free rows of the day are used up.
    FreeLimit(String),
    Failed(String),
}

/// Writes a failure to the log with a new code.
pub fn log(kind: Kind, reason: String) -> Failure {
    let failure = Failure::new(Uuid::new_v4().simple().to_string()[..8].into(), kind, reason);
    if kind == Kind::Refused {
        console_warn!("{}", json!(failure));
    } else {
        console_error!("{}", json!(failure));
    }
    failure
}

impl Problem {
    pub fn failed(reason: impl Display) -> Self {
        let reason = reason.to_string();
        if reason.contains("free tier") { Self::FreeLimit(reason) } else { Self::Failed(reason) }
    }

    pub fn refused(status: StatusCode, text: impl Into<String>) -> Self {
        Self::Refused(status, text.into())
    }

    /// The status and the text for the person. The log gets the same code with the reason, so both can be matched.
    fn report(self) -> (StatusCode, &'static str, String) {
        let refused;
        let failed = format!("{FAILED} Try again in a minute. If it stays, send us the code.");
        let (status, kind, text, reason) = match self {
            Self::Refused(status, text) => {
                refused = text;
                (status, Kind::Refused, refused.as_str(), refused.clone())
            }
            Self::GitHub(reason) => {
                (StatusCode::BAD_GATEWAY, Kind::GitHub, "GitHub does not answer now. Try again in a minute.", reason)
            }
            Self::FreeLimit(reason) => (
                StatusCode::SERVICE_UNAVAILABLE,
                Kind::FreeLimit,
                "MergeFloor used its free limit for today. It works again at 00:00 UTC.",
                reason,
            ),
            Self::Failed(reason) => (StatusCode::INTERNAL_SERVER_ERROR, Kind::Failed, failed.as_str(), reason),
        };
        let failure = log(kind, reason);
        (status, failure.kind, failure.tell(text))
    }

    /// The answer for a program.
    pub fn into_json(self) -> (StatusCode, String) {
        let (status, _, text) = self.report();
        (status, json!({ "error": text }).to_string())
    }
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        Self::GitHub(error.to_string())
    }
}

impl From<worker::Error> for Problem {
    fn from(error: worker::Error) -> Self {
        Self::failed(error)
    }
}

impl From<serde_json::Error> for Problem {
    fn from(error: serde_json::Error) -> Self {
        Self::failed(error)
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let (status, _, text) = self.report();
        (status, Json(json!({ "error": text }))).into_response()
    }
}

/// The text goes into a page, so no text of a request can become a tag.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// A problem for a person who opened an address. They get a page, and never a redirect to the same address.
pub struct PageProblem(Problem);

impl<T: Into<Problem>> From<T> for PageProblem {
    fn from(problem: T) -> Self {
        Self(problem.into())
    }
}

impl IntoResponse for PageProblem {
    fn into_response(self) -> Response {
        let (status, kind, text) = self.0.report();
        (status, Html(PAGE.replace("{{text}}", &escape(&text)).replace("{{kind}}", kind))).into_response()
    }
}
