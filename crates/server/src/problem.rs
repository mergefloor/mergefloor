//! What a person sees when something fails, and what the log gets.

use axum::{
    Json,
    body::to_bytes,
    extract::{
        FromRequest, MatchedPath, Request,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use mergefloor_core::error::{
    AREAS_NOT_READABLE, AreaError, FAILED, Failure, Kind, LIMITS_NOT_READABLE, LimitError, ReadError, RequestError,
};
use mergefloor_github::Error;
use serde::de::DeserializeOwned;
use serde_json::json;
use tracing::{Instrument, Span, error, field, info_span, warn};

/// The longest error text of another layer.
const LONGEST: usize = 4096;

/// An error that the page shows.
#[derive(Debug)]
pub enum Problem {
    UnknownHost,
    Query(QueryRejection),
    Request(RequestError),
    NothingAt(String),
    RepoName,
    /// The pattern that tracks the repo.
    TrackedBy(String),
    Area(AreaError),
    Limit(LimitError),
    /// The body is not the JSON that the route needs.
    Body(JsonRejection),
    /// An error answer of another layer, for example the file route or the cross-site check.
    Layer(StatusCode, String),
    GitHub(Error),
    /// A change is only in memory.
    NotSaved(anyhow::Error),
    /// The page still works, but without the areas.
    Areas(ReadError),
    /// The page still works, but without the max values.
    Limits(ReadError),
    Failed(serde_json::Error),
}

/// Marks an answer that has a code already.
#[derive(Clone)]
struct Reported;

impl Problem {
    /// The status and the text for the person. The log gets the same code with the reason.
    pub fn report(self) -> (StatusCode, String) {
        const FAILURE: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;
        let failed = || format!("{FAILED} Look for the code in the log of the server");
        let refused = |status, text: String| (status, Kind::Refused, text.clone(), text);
        let (status, kind, text, reason) = match self {
            Self::UnknownHost => {
                refused(StatusCode::FORBIDDEN, "Unknown host. Add its name to ALLOWED_HOSTS of the server".into())
            }
            Self::Query(rejection) => (
                rejection.status(),
                Kind::Refused,
                "The address has a wrong value. Correct it, then try again".into(),
                rejection.body_text(),
            ),
            Self::Request(error) => refused(StatusCode::BAD_REQUEST, error.to_string()),
            Self::NothingAt(path) => refused(StatusCode::NOT_FOUND, format!("Nothing at {path}")),
            Self::RepoName => refused(StatusCode::BAD_REQUEST, "Use the form owner/repo or owner/name-*".into()),
            Self::TrackedBy(pattern) => {
                refused(StatusCode::CONFLICT, format!("The pattern {pattern} tracks this repo"))
            }
            Self::Area(error) => refused(StatusCode::BAD_REQUEST, error.to_string()),
            Self::Limit(error) => refused(StatusCode::BAD_REQUEST, error.to_string()),
            Self::Body(rejection) => {
                (rejection.status(), Kind::Refused, body_text(&rejection).into(), rejection.body_text())
            }
            Self::Layer(status, reason) if status.is_client_error() => {
                (status, Kind::Refused, layer_text(status).into(), reason)
            }
            Self::Layer(status, reason) => (status, Kind::Failed, failed(), reason),
            Self::GitHub(error) => (StatusCode::BAD_GATEWAY, Kind::GitHub, error.to_string(), error.to_string()),
            Self::NotSaved(error) => (
                FAILURE,
                Kind::NotSaved,
                "The change is not saved, and a restart loses it. Check the disk of the server, restart it, then make the change again".into(),
                format!("{error:#}"),
            ),
            Self::Areas(error) => (
                FAILURE,
                Kind::AreasNotReadable,
                AREAS_NOT_READABLE.into(),
                error.to_string(),
            ),
            Self::Limits(error) => (
                FAILURE,
                Kind::LimitsNotReadable,
                LIMITS_NOT_READABLE.into(),
                error.to_string(),
            ),
            Self::Failed(error) => (FAILURE, Kind::Failed, failed(), error.to_string()),
        };
        let failure = Failure::new(format!("{:08x}", fastrand::u32(..)), kind, reason);
        let told = failure.tell(&text);
        let Failure { event, code, kind, reason } = failure;
        if status.is_server_error() {
            Span::current().record("otel.status_code", "ERROR");
            error!(event, code, kind, reason);
        } else {
            warn!(event, code, kind, reason);
        }
        (status, told)
    }
}

fn layer_text(status: StatusCode) -> &'static str {
    match status {
        StatusCode::FORBIDDEN => "The request came from a different site. Open the page of this server, then try again",
        StatusCode::NOT_FOUND => "Nothing is at this address. Open the start page",
        StatusCode::METHOD_NOT_ALLOWED => "This address does not support this method",
        _ => "The request is not correct. Correct it, then send it again",
    }
}

fn body_text(rejection: &JsonRejection) -> &'static str {
    match rejection {
        JsonRejection::MissingJsonContentType(_) => "Send the header Content-Type: application/json",
        JsonRejection::JsonSyntaxError(_) => "The request is not valid JSON. Correct it, then send it again",
        JsonRejection::JsonDataError(_) => {
            "The JSON misses a field or has a wrong type. Correct it, then send it again"
        }
        _ if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => "The request is too large. Send less data",
        _ => "The request did not arrive in full. Send it again",
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let (status, text) = self.report();
        let mut answer = (status, Json(json!({ "error": text }))).into_response();
        answer.extensions_mut().insert(Reported);
        answer
    }
}

macro_rules! from {
    ($($error:ty => $variant:ident),+ $(,)?) => {
        $(impl From<$error> for Problem {
            fn from(error: $error) -> Self {
                Self::$variant(error)
            }
        })+
    };
}

from! {
    QueryRejection => Query,
    RequestError => Request,
    AreaError => Area,
    LimitError => Limit,
    JsonRejection => Body,
    Error => GitHub,
    serde_json::Error => Failed,
}

/// The JSON body of a request. A body that is not valid becomes a [`Problem`].
pub struct Body<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = Problem;

    async fn from_request(request: Request, state: &S) -> Result<Self, Problem> {
        let Json(body) = Json::from_request(request, state).await?;
        Ok(Self(body))
    }
}

/// The trace id of a W3C `traceparent` header.
fn trace_id(request: &Request) -> Option<&str> {
    let id = request.headers().get("traceparent")?.to_str().ok()?.split('-').nth(1)?;
    let is_valid = id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) && id.bytes().any(|b| b != b'0');
    is_valid.then_some(id)
}

/// Puts each request in a span, so each log line of it has the route and the ids of the trace.
/// The trace is the one of the caller, or a new one. Each error answer gets a code.
pub async fn trace(request: Request, next: Next) -> Response {
    let span = info_span!(
        "request",
        http.request.method = %request.method(),
        // The template, because a path can have the name of a private repo.
        http.route = request.extensions().get::<MatchedPath>().map_or("other", MatchedPath::as_str),
        trace_id = trace_id(&request).map_or_else(|| format!("{:032x}", fastrand::u128(1..)), str::to_owned),
        span_id = format!("{:016x}", fastrand::u64(1..)),
        http.response.status_code = field::Empty,
        otel.status_code = field::Empty,
    );
    let answer = async { with_code(next.run(request).await).await }.instrument(span.clone()).await;
    span.record("http.response.status_code", answer.status().as_u16());
    answer
}

/// Turns an error answer of another layer into a [`Problem`]. Its text goes only to the log.
async fn with_code(answer: Response) -> Response {
    let status = answer.status();
    if !(status.is_client_error() || status.is_server_error()) || answer.extensions().get::<Reported>().is_some() {
        return answer;
    }
    let (mut parts, body) = answer.into_parts();
    let reason = match to_bytes(body, LONGEST).await {
        Ok(text) => String::from_utf8_lossy(&text).into_owned(),
        Err(error) => format!("The answer has no readable text: {error}"),
    };
    let mut answer = Problem::Layer(status, reason).into_response();
    parts.headers.remove(header::CONTENT_TYPE);
    parts.headers.remove(header::CONTENT_LENGTH);
    answer.headers_mut().extend(parts.headers);
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_a_valid_trace_id() {
        let id = |header: &str| {
            let request = Request::builder().header("traceparent", header).body(axum::body::Body::empty()).unwrap();
            trace_id(&request).map(str::to_owned)
        };
        let valid = "4bf92f3577b34da6a3ce929d0e0e4736";
        assert_eq!(id(&format!("00-{valid}-00f067aa0ba902b7-01")).as_deref(), Some(valid));
        assert_eq!(id("00-nope-00f067aa0ba902b7-01"), None);
        assert_eq!(id("00-00000000000000000000000000000000-00f067aa0ba902b7-01"), None);
    }

    #[test]
    fn hides_the_reason_of_a_failure() {
        let (status, text) = Problem::NotSaved(anyhow::anyhow!("the disk is full")).report();
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(text.contains("not saved") && text.contains(". Code: ") && !text.contains("full"), "{text}");
    }
}
