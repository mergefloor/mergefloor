//! The proxy answers pushes as git expects, and asks the claim service before it forwards one.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, RwLock};

use axum::Router;
use axum::body::to_bytes;
use axum::extract::Request;
use axum::http::HeaderMap;
use mergefloor_claims_client::gate::{Claims, Unavailable, Verdict};
use mergefloor_claims_client::packet::MAX_COMMANDS;
use mergefloor_claims_client::proxy::{self, Proxy};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const OLD: &str = "0000000000000000000000000000000000000000";
const NEW: &str = "1111111111111111111111111111111111111111";
const RECEIVE: &str = "/o/r.git/git-receive-pack";

/// One pkt-line. The text includes its newline.
fn pkt(text: &str) -> String {
    format!("{:04x}{text}", text.len() + 4)
}

/// A push body with one command per ref. The first command carries the capabilities after a NUL byte.
fn push_body(refs: &[&str], caps: &str) -> Vec<u8> {
    let mut body = Vec::new();
    for (i, name) in refs.iter().enumerate() {
        let tail = if i == 0 { format!("\0{caps}") } else { String::new() };
        body.extend(pkt(&format!("{OLD} {NEW} {name}{tail}\n")).into_bytes());
    }
    body.extend_from_slice(b"0000");
    body
}

/// The text of a report. With side-band, only band 1 counts.
fn report_text(bytes: &[u8], side_band: bool) -> String {
    let mut text = Vec::new();
    let mut at = 0;
    while at + 4 <= bytes.len() {
        let len = usize::from_str_radix(std::str::from_utf8(&bytes[at..at + 4]).unwrap(), 16).unwrap();
        if len == 0 {
            at += 4;
            continue;
        }
        let data = &bytes[at + 4..at + len];
        if !side_band {
            text.extend_from_slice(data);
        } else if data.first() == Some(&1) {
            // The report is pkt-lines again, inside band 1.
            text.extend_from_slice(report_text(&data[1..], false).as_bytes());
        }
        at += len;
    }
    String::from_utf8_lossy(&text).into_owned()
}

/// One check the proxy made: repo, refs and claim token.
type Seen = Vec<(String, Vec<String>, Option<String>)>;

/// The fake claim service. It refuses with `refuse`, or fails with `cause`, and records each check.
#[derive(Clone, Default)]
struct Fake {
    cause: Option<Unavailable>,
    refuse: Option<String>,
    seen: Arc<Mutex<Seen>>,
}

impl Fake {
    fn checks(&self) -> Seen {
        self.seen.lock().unwrap().clone()
    }
}

impl Claims for Fake {
    async fn check(&self, repo: &str, refs: &[String], token: Option<&str>) -> Result<Verdict, Unavailable> {
        self.seen.lock().unwrap().push((repo.into(), refs.to_vec(), token.map(String::from)));
        if let Some(cause) = self.cause {
            return Err(cause);
        }
        Ok(self.refuse.clone().map_or(Verdict::Allowed, Verdict::Refused))
    }

    async fn enabled(&self) -> Result<Vec<String>, Unavailable> {
        Ok(Vec::new())
    }
}

/// Every request the upstream got: the method, the path with its query, and the headers.
type Upstream = Arc<Mutex<Vec<(String, HeaderMap)>>>;

/// A counting upstream. It answers 200 to every request.
async fn upstream() -> (String, Upstream) {
    let seen: Upstream = Arc::default();
    let state = seen.clone();
    let app = Router::new().fallback(move |request: Request| {
        let state = state.clone();
        async move {
            let (parts, body) = request.into_parts();
            let _ = to_bytes(body, usize::MAX).await;
            let path = parts.uri.path_and_query().map_or("", |p| p.as_str());
            state.lock().unwrap().push((format!("{} {path}", parts.method), parts.headers));
            "forwarded"
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

/// Starts the proxy on a loopback port from `listen(0)`, in front of `upstream`.
async fn start(fake: Fake, saved: Option<Vec<String>>, upstream: &str) -> u16 {
    let listener = proxy::listen(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Proxy {
        claims: fake,
        http: reqwest::Client::new(),
        upstream: upstream.into(),
        port,
        login: None,
        saved: RwLock::new(saved),
    };
    tokio::spawn(async move { axum::serve(listener, proxy::app(Arc::new(state))).await.unwrap() });
    port
}

async fn post(port: u16, path: &str, body: Vec<u8>) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}{path}"))
        .header("content-type", "application/x-git-receive-pack-request")
        .body(body)
        .send()
        .await
        .unwrap()
}

/// Sends raw request bytes and returns the answer. A reset after the answer is not an error.
/// The write half stays open until the answer is read, so the server never sees an early end of the request.
async fn raw(port: u16, request: &[u8]) -> String {
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (mut reader, mut writer) = stream.into_split();
    let write = async {
        let _ = writer.write_all(request).await;
    };
    let read = async {
        let mut answer = Vec::new();
        let _ = reader.read_to_end(&mut answer).await;
        answer
    };
    let ((), answer) = tokio::join!(write, read);
    String::from_utf8_lossy(&answer).into_owned()
}

/// A raw POST with a `Content-Length` head. The body may be larger than the proxy reads.
fn raw_post(port: u16, path: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

#[tokio::test]
async fn the_listener_binds_loopback_on_the_given_port() {
    let listener = proxy::listen(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(addr.port(), 0);
    tokio::net::TcpStream::connect(addr).await.unwrap();
}

#[tokio::test]
async fn a_refused_push_gets_a_plain_report_and_upstream_gets_nothing() {
    let (url, upstream_seen) = upstream().await;
    let fake = Fake { refuse: Some("claimed by another session".into()), ..Fake::default() };
    let port = start(fake.clone(), None, &url).await;
    let answer = post(port, RECEIVE, push_body(&["refs/heads/a", "refs/heads/b"], "report-status")).await;
    assert_eq!(answer.status(), 200);
    assert_eq!(answer.headers()["content-type"], "application/x-git-receive-pack-result");
    let text = report_text(&answer.bytes().await.unwrap(), false);
    assert_eq!(
        text,
        "unpack ok\nng refs/heads/a claimed by another session\nng refs/heads/b claimed by another session\n"
    );
    assert!(upstream_seen.lock().unwrap().is_empty());
    assert_eq!(fake.checks().len(), 1);
}

#[tokio::test]
async fn a_refusal_with_side_band_is_sent_in_band_one() {
    let (url, upstream_seen) = upstream().await;
    let fake = Fake { refuse: Some("claimed by another session".into()), ..Fake::default() };
    let port = start(fake, None, &url).await;
    let answer = post(port, RECEIVE, push_body(&["refs/heads/main"], "report-status side-band-64k")).await;
    assert_eq!(answer.headers()["content-type"], "application/x-git-receive-pack-result");
    let bytes = answer.bytes().await.unwrap();
    assert_eq!(bytes[4], 1, "the first pkt-line is band 1");
    assert_eq!(report_text(&bytes, true), "unpack ok\nng refs/heads/main claimed by another session\n");
    assert!(upstream_seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_allowed_push_is_checked_once_and_forwarded_without_the_claim_header() {
    let (url, upstream_seen) = upstream().await;
    let fake = Fake::default();
    let port = start(fake.clone(), None, &url).await;
    let answer = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}{RECEIVE}"))
        .header("x-claim", "mfc_secret")
        .body(push_body(&["refs/heads/main"], "report-status"))
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    assert_eq!(
        fake.checks(),
        [("o/r".to_string(), vec!["refs/heads/main".to_string()], Some("mfc_secret".to_string()))]
    );
    let seen = upstream_seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, format!("POST {RECEIVE}"));
    assert!(!seen[0].1.contains_key("x-claim"));
}

#[tokio::test]
async fn the_info_refs_get_keeps_its_query() {
    let (url, upstream_seen) = upstream().await;
    let port = start(Fake::default(), None, &url).await;
    let answer =
        reqwest::get(format!("http://127.0.0.1:{port}/o/r.git/info/refs?service=git-receive-pack")).await.unwrap();
    assert_eq!(answer.status(), 200);
    assert_eq!(upstream_seen.lock().unwrap()[0].0, "GET /o/r.git/info/refs?service=git-receive-pack");
}

#[tokio::test]
async fn while_the_service_is_down_a_listed_repo_is_refused_and_an_unlisted_one_passes() {
    let (url, upstream_seen) = upstream().await;
    let down = Fake { cause: Some(Unavailable::Down), ..Fake::default() };
    let port = start(down.clone(), Some(vec!["o/r".into()]), &url).await;
    let refused = post(port, RECEIVE, push_body(&["refs/heads/main"], "report-status")).await;
    let text = refused.text().await.unwrap();
    assert!(text.contains("ng refs/heads/main"), "{text}");
    assert!(text.contains("this repo is enabled"), "{text}");
    assert!(upstream_seen.lock().unwrap().is_empty());

    let port = start(down, Some(vec!["o/other".into()]), &url).await;
    let passed = post(port, RECEIVE, push_body(&["refs/heads/main"], "report-status")).await;
    assert_eq!(passed.status(), 200);
    assert_eq!(upstream_seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn without_a_saved_list_a_down_service_refuses_and_a_login_failure_names_the_command() {
    let (url, upstream_seen) = upstream().await;
    let down = Fake { cause: Some(Unavailable::Down), ..Fake::default() };
    let port = start(down, None, &url).await;
    let text = post(port, RECEIVE, push_body(&["refs/heads/main"], "report-status")).await.text().await.unwrap();
    assert!(text.contains("no saved repo list exists"), "{text}");

    let login = Fake { cause: Some(Unavailable::Login), ..Fake::default() };
    let port = start(login, None, &url).await;
    let text = post(port, RECEIVE, push_body(&["refs/heads/main"], "report-status")).await.text().await.unwrap();
    assert!(text.contains("mergefloor login"), "{text}");
    assert!(upstream_seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn requests_outside_the_two_routes_get_403_and_no_upstream_request() {
    let (url, upstream_seen) = upstream().await;
    let fake = Fake::default();
    let port = start(fake.clone(), None, &url).await;
    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}");
    let body = push_body(&["refs/heads/main"], "report-status");
    let requests = [
        client.get(format!("{base}/o/r.git/HEAD")),
        client.get(format!("{base}/o/r.git/info/refs")),
        client.get(format!("{base}/o/r.git/info/refs?service=git-upload-pack")),
        client.post(format!("{base}/o/r.git/HEAD")).body(body.clone()),
        client.post(format!("{base}{RECEIVE}?x=1")).body(body.clone()),
        client
            .get(format!("{base}/o/r.git/info/refs?service=git-receive-pack"))
            .header("origin", "https://evil.example"),
        client.post(format!("{base}{RECEIVE}")).header("content-encoding", "gzip").body(body),
    ];
    for request in requests {
        assert_eq!(request.send().await.unwrap().status(), 403);
    }
    assert!(upstream_seen.lock().unwrap().is_empty());
    assert!(fake.checks().is_empty());
}

#[tokio::test]
async fn a_wrong_host_gets_403() {
    let (url, upstream_seen) = upstream().await;
    let port = start(Fake::default(), None, &url).await;
    let answer = raw(
        port,
        b"GET /o/r.git/info/refs?service=git-receive-pack HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
    assert!(upstream_seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn malformed_push_bodies_get_400_and_no_upstream_request() {
    let (url, upstream_seen) = upstream().await;
    let fake = Fake::default();
    let port = start(fake.clone(), None, &url).await;
    let bodies = [
        format!("{}0000", pkt("push-cert\0report-status\n")).into_bytes(),
        format!("{}0000", pkt("unknown-command refs/heads/main\n")).into_bytes(),
        format!("{}0000", pkt("abc def refs/heads/main\n")).into_bytes(),
        // The body ends before the flush packet.
        pkt(&format!("{OLD} {NEW} refs/heads/main\n")).into_bytes(),
    ];
    for body in bodies {
        assert_eq!(post(port, RECEIVE, body).await.status(), 400);
    }
    assert!(upstream_seen.lock().unwrap().is_empty());
    assert!(fake.checks().is_empty());
}

#[tokio::test]
async fn more_than_one_mebibyte_of_commands_gets_413_and_no_upstream_request() {
    let (url, upstream_seen) = upstream().await;
    let fake = Fake::default();
    let port = start(fake.clone(), None, &url).await;
    let line = pkt(&format!("{OLD} {NEW} refs/heads/x\n"));
    let body = line.repeat(MAX_COMMANDS / line.len() + 1);
    let answer = raw(port, &raw_post(port, RECEIVE, body.as_bytes())).await;
    assert!(answer.starts_with("HTTP/1.1 413"), "{answer}");
    assert!(upstream_seen.lock().unwrap().is_empty());
    assert!(fake.checks().is_empty());
}

#[tokio::test]
async fn a_shallow_line_passes_and_the_check_gets_only_the_refs() {
    let (url, upstream_seen) = upstream().await;
    let fake = Fake::default();
    let port = start(fake.clone(), None, &url).await;
    let mut body = pkt(&format!("shallow {OLD}\n")).into_bytes();
    body.extend(push_body(&["refs/heads/main"], "report-status"));
    assert_eq!(post(port, RECEIVE, body).await.status(), 200);
    assert_eq!(fake.checks()[0].1, ["refs/heads/main"]);
    assert_eq!(upstream_seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_forbidden_push_with_a_large_body_still_gets_its_full_403() {
    let (url, upstream_seen) = upstream().await;
    let fake = Fake::default();
    let port = start(fake.clone(), None, &url).await;
    let body = vec![b'x'; 8 * 1024 * 1024];
    let answer = raw(port, &raw_post(port, "/o/r.git/HEAD", &body)).await;
    assert!(answer.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{answer}");
    assert!(upstream_seen.lock().unwrap().is_empty());
    assert!(fake.checks().is_empty());
}

#[tokio::test]
async fn a_malformed_push_with_a_large_body_still_gets_its_full_400() {
    let (url, upstream_seen) = upstream().await;
    let fake = Fake::default();
    let port = start(fake.clone(), None, &url).await;
    let mut body = pkt("abc def refs/heads/main\n").into_bytes();
    body.extend(vec![b'x'; 8 * 1024 * 1024]);
    let answer = raw(port, &raw_post(port, RECEIVE, &body)).await;
    assert!(answer.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{answer}");
    assert!(upstream_seen.lock().unwrap().is_empty());
    assert!(fake.checks().is_empty());
}
