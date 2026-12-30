//! The local git proxy. It has one GET route (info/refs) and one POST route (git-receive-pack). It asks the claim service before it forwards a push.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::io;
use std::net::Ipv4Addr;
use std::sync::{Arc, mpsc};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use futures_util::{Stream, StreamExt, stream};
use gix_packetline::Channel;
use gix_packetline::blocking_io::encode::{band_to_write, data_to_write, flush_to_write};
use subtle::ConstantTimeEq;
use tokio::sync::RwLock;
use tracing::Instrument;

use crate::error::{Error, WithCause};
use crate::gate::{self, Claims, Verdict};
use crate::packet::{self, Push, Refusal, Scan};

/// The header git sends with the claim token. It is never forwarded upstream.
const CLAIM_HEADER: &str = "x-claim";

/// The header that carries the proxy key. It is never forwarded upstream.
const KEY_HEADER: &str = "x-proxy-key";

/// The only client headers forwarded upstream.
const FORWARDED: [&str; 4] = ["content-type", "accept", "git-protocol", "user-agent"];

/// The most bytes read from a request that is refused before or at the key check.
const MAX_REFUSED: usize = 16 * 1024 * 1024;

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
    /// Proxy key. Each request must send it in `x-proxy-key`. An empty key refuses every request.
    pub key: String,
    /// Enabled repos from the last good refresh. `None` means no list was ever saved.
    pub saved: RwLock<Option<Vec<String>>>,
}

/// Builds the router. Every request that is not one of the two routes gets a refusal.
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
/// Returns `Error::Bind` when the port is taken or not allowed.
pub async fn listen(port: u16) -> Result<tokio::net::TcpListener, Error> {
    tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.map_err(|source| Error::Bind { port, source })
}

enum Route {
    Info,
    Push,
}

fn route(method: &Method, path: &str, query: Option<&str>) -> Option<Route> {
    let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    match (method, parts.as_slice(), query) {
        (&Method::GET, [_, _, "info", "refs"], Some("service=git-receive-pack")) => Some(Route::Info),
        (&Method::POST, [_, _, "git-receive-pack"], None) => Some(Route::Push),
        _ => None,
    }
}

/// True when the request carries the proxy key. An empty key refuses every request.
fn has_key<C>(proxy: &Proxy<C>, headers: &HeaderMap) -> bool {
    !proxy.key.is_empty()
        && headers.get(KEY_HEADER).is_some_and(|value| bool::from(value.as_bytes().ct_eq(proxy.key.as_bytes())))
}

/// A short random code that ties the text a person reads to the log lines of one request. It is not a secret.
fn trace_code() -> String {
    format!("{:08x}", RandomState::new().build_hasher().finish() >> 32)
}

/// Logs why a request failed or was refused, and returns the text for the person, with the trace code.
fn told(text: &str, trace: &str) -> String {
    tracing::warn!(error = text, "a request failed or was refused");
    format!("{text} (trace code {trace})")
}

/// The plain HTTP answer of `error`.
fn plain(error: &Error, trace: &str) -> Response {
    (error.status(), told(&error.to_string(), trace)).into_response()
}

/// Gives the request its trace code. The span puts the code on every log line of the request.
async fn handle<C: Claims>(State(proxy): State<Arc<Proxy<C>>>, request: Request) -> Response {
    let trace = trace_code();
    let span = tracing::warn_span!("request", %trace, path = request.uri().path());
    answer(&proxy, request, &trace).instrument(span).await
}

async fn answer<C: Claims>(proxy: &Proxy<C>, request: Request, trace: &str) -> Response {
    let (parts, body) = request.into_parts();
    let host = format!("127.0.0.1:{}", proxy.port);
    if parts.headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(host.as_str()) {
        return refuse(body, &Error::Host(proxy.port), trace).await;
    }
    if parts.headers.contains_key(header::ORIGIN) {
        return refuse(body, &Error::Origin, trace).await;
    }
    if !has_key(proxy, &parts.headers) {
        return refuse(body, &Error::Key, trace).await;
    }
    let Some(kind) = route(&parts.method, parts.uri.path(), parts.uri.query()) else {
        return refuse(body, &Error::Route, trace).await;
    };
    let Some(repo) = gate::repo_of(parts.uri.path()) else {
        return refuse(body, &Error::Path, trace).await;
    };
    match kind {
        Route::Info => upstream(proxy, Method::GET, &parts.uri, &parts.headers, None)
            .await
            .unwrap_or_else(|error| plain(&error, trace)),
        Route::Push => push(proxy, &repo, &parts.uri, &parts.headers, body, trace).await,
    }
}

async fn push<C: Claims>(
    proxy: &Proxy<C>,
    repo: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
    trace: &str,
) -> Response {
    let mut stream = body.into_data_stream();
    if headers.contains_key(header::CONTENT_ENCODING) {
        return fail_push(&mut stream, &Error::Encoding, trace).await;
    }
    let mut scanner = packet::Scanner::default();
    let mut seen = Vec::new();
    let push = loop {
        let scan = match stream.next().await {
            Some(Ok(chunk)) => {
                seen.extend_from_slice(&chunk);
                scanner.scan(&chunk)
            }
            Some(Err(cause)) => return fail_push(&mut stream, &Error::Body(cause), trace).await,
            None => return fail_push(&mut stream, &Error::Incomplete, trace).await,
        };
        match scan {
            Scan::Done(push) => break push,
            Scan::NeedMore => {}
            Scan::Refused(Refusal::TooLarge) => return fail_push(&mut stream, &Error::TooLarge, trace).await,
            Scan::Refused(Refusal::Certificate) => return fail_push(&mut stream, &Error::Certificate, trace).await,
            Scan::Refused(Refusal::RefName) => return fail_push(&mut stream, &Error::RefName, trace).await,
            Scan::Refused(Refusal::Malformed) => return fail_push(&mut stream, &Error::Malformed, trace).await,
        }
    };
    if push.refs.is_empty() {
        // git sends a bare `0000` before a large pack. It changes no ref, so it needs no claim check.
        drain(&mut stream, usize::MAX).await;
        let probe = reqwest::Body::from(b"0000".to_vec());
        return match upstream(proxy, Method::POST, uri, headers, Some(probe)).await {
            Ok(response) => response,
            Err(error) => fail_push(&mut stream, &error, trace).await,
        };
    }
    let Ok(token) = headers.get(CLAIM_HEADER).map(|value| value.to_str()).transpose() else {
        drain(&mut stream, usize::MAX).await;
        return refusal(&push, &Error::ClaimToken, trace);
    };
    let verdict = match proxy.claims.check(repo, &push.refs, token).await {
        Ok(verdict) => verdict,
        Err(cause) => {
            tracing::warn!(repo, kind = ?cause, "the claims service does not answer, the saved repo list decides");
            let saved = proxy.saved.read().await;
            gate::when_down(repo, saved.as_deref(), cause)
        }
    };
    match verdict {
        Verdict::Refused(reason) => {
            // Git sends the whole pack before it reads the report. Drain it, or git shows only a hang-up.
            drain(&mut stream, usize::MAX).await;
            refusal(&push, &Error::Refused(reason), trace)
        }
        Verdict::Allowed => {
            // The bytes already read go first, then the rest of the pack streams without buffering.
            let head = stream::once(std::future::ready(Ok::<Bytes, axum::Error>(Bytes::from(seen))));
            // reqwest hides why the body stopped, so the cause of a broken upload goes through a channel.
            let (tell, broken) = mpsc::channel();
            let body = head.chain(stream).map(move |chunk| {
                chunk.map_err(|cause| {
                    let _ = tell.send(cause);
                    io::Error::other("the upload of the push broke")
                })
            });
            let sent = upstream(proxy, Method::POST, uri, headers, Some(reqwest::Body::wrap_stream(body))).await;
            match sent.map_err(|error| broken.try_recv().map_or(error, Error::Body)) {
                Ok(response) => response,
                // GitHub may have taken the push, so no ref is reported as rejected.
                Err(error @ Error::Answer(_)) if push.side_band => remote_error(&error, trace),
                Err(error @ Error::Answer(_)) => plain(&error, trace),
                Err(error) => refusal(&push, &error, trace),
            }
        }
    }
}

/// Discards the request body up to `MAX_REFUSED`, then answers with `error`. The sender may have no key, so it
/// cannot hold the proxy with an endless body.
async fn refuse(body: Body, error: &Error, trace: &str) -> Response {
    drain(&mut body.into_data_stream(), MAX_REFUSED).await;
    plain(error, trace)
}

/// Answers a push that failed before its command list was read. The refs are not known, so the answer names none.
async fn fail_push<S>(stream: &mut S, error: &Error, trace: &str) -> Response
where
    S: Stream<Item = Result<Bytes, axum::Error>> + Unpin,
{
    // Unread bytes make the kernel reset the socket, and the reset drops the answer. Drain first.
    drain(stream, usize::MAX).await;
    remote_error(error, trace)
}

/// Puts the text of `error` in a band 3 packet, which git prints as a remote error.
fn remote_error(error: &Error, trace: &str) -> Response {
    let text = told(&error.to_string(), trace);
    let mut band = Vec::new();
    let written = band_to_write(Channel::Error, text.as_bytes(), &mut band).and_then(|_| flush_to_write(&mut band));
    if let Err(cause) = written {
        tracing::warn!(error = %cause.with_cause(), "could not write the reason of a failed push for git");
        return (error.status(), text).into_response();
    }
    result(band)
}

/// Reads and discards the rest of a request body, and stops after `limit` bytes.
async fn drain<S>(stream: &mut S, limit: usize)
where
    S: Stream<Item = Result<Bytes, axum::Error>> + Unpin,
{
    let mut read = 0;
    while read < limit {
        match stream.next().await {
            Some(Ok(chunk)) => read += chunk.len(),
            Some(Err(cause)) => {
                tracing::warn!(error = %cause.with_cause(), "could not read the rest of a refused request");
                return;
            }
            None => return,
        }
    }
}

/// Forwards one request. Only the listed headers go upstream, plus the login key.
async fn upstream<C>(
    proxy: &Proxy<C>,
    method: Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Option<reqwest::Body>,
) -> Result<Response, Error> {
    let target = format!("{}{}", proxy.upstream, uri.path_and_query().map_or("", |pq| pq.as_str()));
    let is_push = method == Method::POST;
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
    // After the connection is up, GitHub may have the whole push. Then the text must say so.
    let answer = request.send().await.map_err(|cause| {
        if is_push && !cause.is_connect() { Error::Answer(cause) } else { Error::Unreachable(cause) }
    })?;
    let status = answer.status();
    if status == StatusCode::UNAUTHORIZED {
        return Err(Error::Login);
    }
    let content_type = answer.headers().get(header::CONTENT_TYPE).cloned();
    // The whole answer is read first, so a cut answer can still give a clear reason.
    let bytes = answer.bytes().await.map_err(if is_push { Error::Answer } else { Error::Unreachable })?;
    let mut response = (status, bytes).into_response();
    if let Some(value) = content_type {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    Ok(response)
}

/// Answers a push that GitHub did not take. With `report-status`, git expects a report: every ref is `ng` with
/// the text of `error`. Without it, `error` is the answer itself.
fn refusal(push: &Push, error: &Error, trace: &str) -> Response {
    if !push.report {
        return plain(error, trace);
    }
    let text = match error {
        // git prints `rejected` before the text of a report, so the reason alone is enough.
        Error::Refused(reason) => reason.to_string(),
        other => other.to_string(),
    };
    let text = told(&text, trace);
    match report(push, &text) {
        Ok(out) => result(out),
        Err(cause) => {
            tracing::warn!(error = %cause.with_cause(), "could not write the report of a refused push");
            (error.status(), text).into_response()
        }
    }
}

/// Writes the report of a refused push: `unpack ok`, one `ng` line per ref, then a flush.
/// With `side-band-64k` the report goes in band 1, in chunks that fit one packet.
fn report(push: &Push, reason: &str) -> io::Result<Vec<u8>> {
    let mut lines = Vec::new();
    data_to_write(b"unpack ok\n", &mut lines)?;
    let reason: String = reason.chars().map(|c| if c == '\n' || c == '\0' { ' ' } else { c }).collect();
    for name in &push.refs {
        data_to_write(format!("ng {name} {reason}\n").as_bytes(), &mut lines)?;
    }
    flush_to_write(&mut lines)?;
    if !push.side_band {
        return Ok(lines);
    }
    let mut banded = Vec::new();
    for chunk in lines.chunks(65515) {
        band_to_write(Channel::Data, chunk, &mut banded)?;
    }
    flush_to_write(&mut banded)?;
    Ok(banded)
}

/// The answer of the POST route: status 200 and the git result type, with the packets in the body.
fn result(body: Vec<u8>) -> Response {
    let mut response = (StatusCode::OK, body).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-git-receive-pack-result"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn drain_stops_an_endless_body_at_the_limit() {
        let mut chunks = 0;
        let mut endless = stream::repeat_with(|| {
            chunks += 1;
            Ok(Bytes::from_static(&[0; 1024]))
        });
        drain(&mut endless, 4096).await;
        drop(endless);
        assert_eq!(chunks, 4);
    }

    #[test]
    fn each_trace_code_is_new_and_has_eight_hex_digits() {
        let (one, two) = (trace_code(), trace_code());
        assert_ne!(one, two);
        assert!(one.len() == 8 && one.chars().all(|c| c.is_ascii_hexdigit()), "{one}");
    }
}
