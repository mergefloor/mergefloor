//! The local git proxy. It accepts two push requests and asks the claim service before it forwards one.

use std::net::Ipv4Addr;
use std::sync::{Arc, RwLock};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use futures_util::{StreamExt, stream};

use crate::gate::{self, Claims, Verdict};
use crate::packet::{self, Push, Refusal, Scan};

/// The header git sends with the claim token. It is never forwarded upstream.
const CLAIM_HEADER: &str = "x-claim";

/// The only client headers forwarded upstream.
const FORWARDED: [&str; 4] = ["content-type", "accept", "git-protocol", "user-agent"];

/// Shared state of the proxy.
pub struct Proxy<C> {
    pub claims: C,
    pub http: reqwest::Client,
    /// Upstream origin, for example `https://github.com`. No trailing slash.
    pub upstream: String,
    /// The port the proxy listens on. The Host header must name it.
    pub port: u16,
    /// Login key, sent as the Basic password upstream. Never printed.
    pub login: Option<String>,
    /// Enabled repos from the last good refresh. `None` means no list was ever saved.
    pub saved: RwLock<Option<Vec<String>>>,
}

/// Builds the router. Every request that is not one of the two push routes gets a 403.
pub fn app<C>(proxy: Arc<Proxy<C>>) -> Router
where
    C: Claims + 'static,
{
    Router::new().fallback(handle::<C>).with_state(proxy)
}

/// Binds `127.0.0.1` on `port` and no other address. The caller reads the real port from `local_addr()`.
///
/// # Errors
///
/// Returns the bind error when the port is taken or not allowed.
pub async fn listen(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
}

enum Route {
    Info,
    Push,
}

fn route(method: &Method, path: &str, query: Option<&str>) -> Option<Route> {
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method, parts.as_slice(), query) {
        (&Method::GET, [_, _, "info", "refs"], Some("service=git-receive-pack")) => Some(Route::Info),
        (&Method::POST, [_, _, "git-receive-pack"], None) => Some(Route::Push),
        _ => None,
    }
}

async fn handle<C: Claims>(State(proxy): State<Arc<Proxy<C>>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let host = format!("127.0.0.1:{}", proxy.port);
    if parts.headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(host.as_str()) {
        drain(&mut body.into_data_stream()).await;
        return text(StatusCode::FORBIDDEN, "host not allowed");
    }
    if parts.headers.contains_key(header::ORIGIN) {
        drain(&mut body.into_data_stream()).await;
        return text(StatusCode::FORBIDDEN, "origin not allowed");
    }
    let Some(kind) = route(&parts.method, parts.uri.path(), parts.uri.query()) else {
        drain(&mut body.into_data_stream()).await;
        return text(StatusCode::FORBIDDEN, "route not allowed");
    };
    match kind {
        Route::Info => upstream(&proxy, Method::GET, &parts.uri, &parts.headers, None).await,
        Route::Push => push(&proxy, &parts.uri, &parts.headers, body).await,
    }
}

async fn push<C: Claims>(proxy: &Proxy<C>, uri: &Uri, headers: &HeaderMap, body: Body) -> Response {
    if headers.contains_key(header::CONTENT_ENCODING) {
        drain(&mut body.into_data_stream()).await;
        return text(StatusCode::FORBIDDEN, "content encoding not allowed");
    }
    let mut stream = body.into_data_stream();
    let mut seen = Vec::new();
    let push = loop {
        match packet::scan(&seen) {
            Scan::Done(push) => break push,
            Scan::Refused(Refusal::TooLarge) => {
                // Unread bytes make the kernel reset the socket, and the reset drops the answer. Drain first.
                drain(&mut stream).await;
                return text(StatusCode::PAYLOAD_TOO_LARGE, "command list too large");
            }
            Scan::Refused(Refusal::Malformed) => {
                drain(&mut stream).await;
                return text(StatusCode::BAD_REQUEST, "malformed push");
            }
            Scan::NeedMore => match stream.next().await {
                Some(Ok(chunk)) => seen.extend_from_slice(&chunk),
                Some(Err(_)) => return text(StatusCode::BAD_REQUEST, "broken request body"),
                None => return text(StatusCode::BAD_REQUEST, "malformed push"),
            },
        }
    };
    let Some(repo) = gate::repo_of(uri.path()) else {
        drain(&mut stream).await;
        return text(StatusCode::BAD_REQUEST, "no repo in path");
    };
    let token = headers.get(CLAIM_HEADER).and_then(|v| v.to_str().ok());
    let verdict = match proxy.claims.check(&repo, &push.refs, token).await {
        Ok(verdict) => verdict,
        Err(cause) => {
            let saved = proxy.saved.read().unwrap_or_else(std::sync::PoisonError::into_inner);
            gate::when_down(&repo, saved.as_deref(), cause)
        }
    };
    match verdict {
        Verdict::Refused(reason) => {
            // Git sends the whole pack before it reads the report. Drain it, or git shows only a hang-up.
            drain(&mut stream).await;
            refusal(&push, &reason)
        }
        Verdict::Allowed => {
            // The bytes already read go first, then the rest of the pack streams without buffering.
            let head = stream::once(std::future::ready(Ok::<Bytes, axum::Error>(Bytes::from(seen))));
            let body = reqwest::Body::wrap_stream(head.chain(stream));
            upstream(proxy, Method::POST, uri, headers, Some(body)).await
        }
    }
}

/// Reads and discards the rest of a request body. The client is local git, so this ends with its pack.
async fn drain<S>(stream: &mut S)
where
    S: stream::Stream<Item = Result<Bytes, axum::Error>> + Unpin,
{
    while let Some(Ok(_)) = stream.next().await {}
}

/// Forwards one request. Only the listed headers go upstream, plus the login key.
async fn upstream<C>(
    proxy: &Proxy<C>,
    method: Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Option<reqwest::Body>,
) -> Response {
    let target = format!("{}{}", proxy.upstream, uri.path_and_query().map_or("", |pq| pq.as_str()));
    let mut request = proxy.http.request(method, target);
    for name in FORWARDED {
        if let Some(value) = headers.get(name) {
            request = request.header(name, value.as_bytes());
        }
    }
    if let Some(key) = &proxy.login {
        request = request.basic_auth("x-access-token", Some(key));
    }
    if let Some(body) = body {
        request = request.body(body);
    }
    let Ok(answer) = request.send().await else {
        return text(StatusCode::BAD_GATEWAY, "upstream unreachable");
    };
    let status = StatusCode::from_u16(answer.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let content_type =
        answer.headers().get(header::CONTENT_TYPE).and_then(|v| HeaderValue::from_bytes(v.as_bytes()).ok());
    let Ok(bytes) = answer.bytes().await else {
        return text(StatusCode::BAD_GATEWAY, "upstream answer broken");
    };
    let mut response = (status, bytes).into_response();
    if let Some(value) = content_type {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response
}

/// Answers a refused push the way git expects: every ref is `ng` with the reason.
fn refusal(push: &Push, reason: &str) -> Response {
    let mut out = Vec::new();
    if push.report {
        let mut report = pkt(b"unpack ok\n");
        let reason: String = reason.chars().map(|c| if c == '\n' || c == '\0' { ' ' } else { c }).collect();
        for name in &push.refs {
            report.extend(pkt(format!("ng {name} {reason}\n").as_bytes()));
        }
        report.extend(b"0000");
        if push.side_band {
            for chunk in report.chunks(65515) {
                out.extend(pkt(&[&[1], chunk].concat()));
            }
            out.extend(b"0000");
        } else {
            out = report;
        }
    }
    let mut response = (StatusCode::OK, out).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-git-receive-pack-result"));
    response
}

/// Frames one pkt-line.
fn pkt(data: &[u8]) -> Vec<u8> {
    let mut out = format!("{:04x}", data.len() + 4).into_bytes();
    out.extend_from_slice(data);
    out
}

fn text(status: StatusCode, message: &'static str) -> Response {
    (status, message).into_response()
}
