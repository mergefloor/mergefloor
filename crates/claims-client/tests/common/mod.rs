//! Helpers of the tests: a `git http-backend` server, git with its own config, a fake claim service and raw HTTP.
#![allow(dead_code, reason = "each test file uses a part of these helpers")]

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use mergefloor_claims_client::error::Reason;
use mergefloor_claims_client::gate::{Claims, Unavailable, Verdict};
use mergefloor_claims_client::proxy::{self, Proxy};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::RwLock,
};

pub const TOKEN: &str = "mfc_test";
/// The branch that the fake service locks. Other branches pass without a token.
pub const LOCKED: &str = "refs/heads/main";
/// The proxy key of the tests. Git sends it to the proxy only, from the rig's own config.
pub const KEY: &str = "proxy-test-key";
pub const KEY_HEADER: &str = "x-proxy-key";
/// The push route of the proxy.
pub const RECEIVE: &str = "/o/r.git/git-receive-pack";
pub const OLD: &str = "0000000000000000000000000000000000000000";
pub const NEW: &str = "1111111111111111111111111111111111111111";
pub type Check = (Vec<String>, Option<String>);

/// The fake claim service. It refuses a push that names `LOCKED` unless it carries `TOKEN`.
/// It records each check as the refs and the claim token that came with them.
#[derive(Clone, Default)]
pub struct Locked {
    pub checks: Arc<Mutex<Vec<Check>>>,
}

impl Claims for Locked {
    async fn check(&self, _: &str, refs: &[String], token: Option<&str>) -> Result<Verdict, Unavailable> {
        self.checks.lock().unwrap().push((refs.to_vec(), token.map(str::to_owned)));
        if refs.iter().any(|r| r == LOCKED) && token != Some(TOKEN) {
            return Ok(Verdict::Refused(Reason::Service("claimed by another session".to_owned())));
        }
        Ok(Verdict::Allowed)
    }

    async fn enabled(&self) -> Result<Vec<String>, Unavailable> {
        Ok(Vec::new())
    }
}

/// Every request the backend got: its path and headers.
pub type Seen = Arc<Mutex<Vec<(String, HeaderMap)>>>;

struct Backend {
    root: PathBuf,
    home: PathBuf,
    seen: Seen,
}

/// Runs `git http-backend` for one request. The server accepts pushes because `REMOTE_USER` is set.
async fn cgi(State(state): State<Arc<Backend>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    state.seen.lock().unwrap().push((parts.uri.path().to_owned(), parts.headers.clone()));
    let input = to_bytes(body, usize::MAX).await.unwrap();
    let mut command = tokio::process::Command::new("git");
    command
        .arg("http-backend")
        .env("GIT_PROJECT_ROOT", &state.root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REMOTE_USER", "proxy-test")
        .env("PATH_INFO", parts.uri.path())
        .env("REQUEST_METHOD", parts.method.as_str())
        .env("QUERY_STRING", parts.uri.query().unwrap_or(""))
        .env("CONTENT_LENGTH", input.len().to_string())
        .env("HOME", &state.home)
        .env("GIT_CONFIG_GLOBAL", state.home.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(value) = parts.headers.get(header::CONTENT_TYPE) {
        command.env("CONTENT_TYPE", value.to_str().unwrap());
    }
    if let Some(value) = parts.headers.get("git-protocol") {
        command.env("GIT_PROTOCOL", value.to_str().unwrap());
    }
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(&input).await.unwrap();
    let output = child.wait_with_output().await.unwrap();
    cgi_response(&output.stdout)
}

/// Turns the CGI answer (headers, a blank line, the body) into an HTTP response.
fn cgi_response(out: &[u8]) -> Response {
    let split = out.windows(4).position(|w| w == b"\r\n\r\n").expect("CGI headers");
    let (head, body) = (&out[..split], &out[split + 4..]);
    let mut status = StatusCode::OK;
    let mut headers = Vec::new();
    for line in String::from_utf8_lossy(head).split("\r\n") {
        let Some((name, value)) = line.split_once(": ") else { continue };
        if name.eq_ignore_ascii_case("status") {
            status = StatusCode::from_u16(value[..3].parse().unwrap()).unwrap();
        } else {
            headers.push((HeaderName::from_bytes(name.as_bytes()).unwrap(), HeaderValue::from_str(value).unwrap()));
        }
    }
    let mut response = Response::new(Body::from(body.to_vec()));
    *response.status_mut() = status;
    for (name, value) in headers {
        response.headers_mut().insert(name, value);
    }
    response
}

/// A git command with its own HOME and global config, and no proxy variables.
fn git_command(cwd: &Path, home: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("git");
    command
        .current_dir(cwd)
        .env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env_remove("http_proxy")
        .env_remove("HTTP_PROXY")
        .env_remove("https_proxy")
        .env_remove("HTTPS_PROXY");
    command
}

/// The stderr of a git command, for an assertion message.
pub fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The pushes that reached the backend as `git-receive-pack` POSTs.
pub fn receive_posts(seen: &Seen) -> usize {
    seen.lock().unwrap().iter().filter(|(path, _)| path.ends_with("git-receive-pack")).count()
}

/// One test's world: a bare repo served by the backend, a work repo, and the proxy in front of the backend.
pub struct Rig {
    pub dir: PathBuf,
    pub bare: PathBuf,
    /// The fetch URL of the repo, straight to the backend.
    pub backend_url: String,
    /// The push URL of the repo, through the proxy.
    pub proxy_url: String,
    /// The proxy origin with a trailing slash. Git config for the proxy uses this prefix.
    pub proxy_root: String,
    pub seen: Seen,
    pub claims: Locked,
}

impl Rig {
    pub fn work(&self) -> PathBuf {
        self.dir.join("work")
    }

    /// Runs git in `cwd` with this test's own HOME and config.
    pub async fn git(&self, cwd: &Path, args: &[&str]) -> Output {
        git_command(cwd, &self.dir.join("home")).args(args).output().await.unwrap()
    }

    /// Writes `size` bytes of random (incompressible) data to `file`, commits it and returns the commit id.
    pub async fn commit(&self, cwd: &Path, file: &str, size: usize, seed: u64) -> String {
        std::fs::write(cwd.join(file), random_bytes(size, seed)).unwrap();
        for args in [&["add", file][..], &["commit", "-q", "-m", file]] {
            assert!(self.git(cwd, args).await.status.success());
        }
        let head = self.git(cwd, &["rev-parse", "HEAD"]).await;
        String::from_utf8(head.stdout).unwrap().trim().to_owned()
    }

    /// The commit id of a ref on the server, or `None` when the ref does not exist.
    pub async fn server_ref(&self, name: &str) -> Option<String> {
        let out = self.git(&self.bare, &["rev-parse", "--verify", "-q", name]).await;
        out.status.success().then(|| String::from_utf8(out.stdout).unwrap().trim().to_owned())
    }
}

/// Xorshift bytes. `seed` must not be zero.
fn random_bytes(size: usize, mut seed: u64) -> Vec<u8> {
    (0..size)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 24) as u8
        })
        .collect()
}

/// Starts the backend and the proxy, and makes an empty bare repo `o/r` and an empty work repo. The key goes to the proxy URL only.
pub async fn rig(name: &str) -> Rig {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["home", "server/o", "work"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let home = dir.join("home");
    let bare = dir.join("server/o/r.git");
    let init = git_command(&dir, &home).args(["init", "-q", "--bare"]).arg(&bare).output().await.unwrap();
    assert!(init.status.success(), "{}", stderr(&init));
    let work = git_command(&dir.join("work"), &home).args(["init", "-q"]).output().await.unwrap();
    assert!(work.status.success(), "{}", stderr(&work));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let backend_port = listener.local_addr().unwrap().port();
    let seen: Seen = Arc::default();
    let backend = Arc::new(Backend { root: dir.join("server"), home: home.clone(), seen: seen.clone() });
    let app = Router::new().fallback(cgi).with_state(backend);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let claims = Locked::default();
    let listener = proxy::listen(0).await.unwrap();
    let proxy_port = listener.local_addr().unwrap().port();
    let state = Proxy {
        claims: claims.clone(),
        http: reqwest::Client::new(),
        upstream: format!("http://127.0.0.1:{backend_port}"),
        port: proxy_port,
        login: None,
        key: KEY.into(),
        saved: RwLock::new(None),
    };
    tokio::spawn(async move { axum::serve(listener, proxy::app(Arc::new(state))).await.unwrap() });
    let config = format!("[http \"http://127.0.0.1:{proxy_port}/\"]\n\textraHeader = {KEY_HEADER}: {KEY}\n");
    std::fs::write(home.join("gitconfig"), config).unwrap();

    Rig {
        dir,
        bare,
        backend_url: format!("http://127.0.0.1:{backend_port}/o/r.git"),
        proxy_url: format!("http://127.0.0.1:{proxy_port}/o/r.git"),
        proxy_root: format!("http://127.0.0.1:{proxy_port}/"),
        seen,
        claims,
    }
}

/// One pkt-line. The text includes its newline.
pub fn pkt(text: &str) -> String {
    format!("{:04x}{text}", text.len() + 4)
}

/// A push body with one command per ref. The first command carries the capabilities after a NUL byte.
pub fn push_body(refs: &[&str], caps: &str) -> Vec<u8> {
    let mut body = Vec::new();
    for (i, name) in refs.iter().enumerate() {
        let tail = if i == 0 { format!("\0{caps}") } else { String::new() };
        body.extend(pkt(&format!("{OLD} {NEW} {name}{tail}\n")).into_bytes());
    }
    body.extend_from_slice(b"0000");
    body
}

/// The text of a report. With side-band, only band 1 counts.
pub fn report_text(bytes: &[u8], side_band: bool) -> String {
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
pub type Checked = Vec<(String, Vec<String>, Option<String>)>;

/// The fake claim service of the HTTP tests. It refuses with `refuse`, or fails with `cause`, and records each check.
#[derive(Clone, Default)]
pub struct Fake {
    pub cause: Option<Unavailable>,
    pub refuse: Option<String>,
    pub seen: Arc<Mutex<Checked>>,
}

impl Claims for Fake {
    async fn check(&self, repo: &str, refs: &[String], token: Option<&str>) -> Result<Verdict, Unavailable> {
        self.seen.lock().unwrap().push((repo.into(), refs.to_vec(), token.map(String::from)));
        if let Some(cause) = self.cause {
            return Err(cause);
        }
        Ok(self.refuse.clone().map_or(Verdict::Allowed, |reason| Verdict::Refused(Reason::Service(reason))))
    }

    async fn enabled(&self) -> Result<Vec<String>, Unavailable> {
        Ok(Vec::new())
    }
}

/// Every request the upstream got: the method, the path with its query, the headers and the body.
pub type Upstream = Arc<Mutex<Vec<(String, HeaderMap, Vec<u8>)>>>;

/// A counting upstream. It answers 200 to every request.
pub async fn upstream() -> (String, Upstream) {
    let seen: Upstream = Arc::default();
    let state = seen.clone();
    let app = Router::new().fallback(move |request: Request| {
        let state = state.clone();
        async move {
            let (parts, body) = request.into_parts();
            let bytes = to_bytes(body, usize::MAX).await.unwrap_or_default().to_vec();
            let path = parts.uri.path_and_query().map_or("", |p| p.as_str());
            state.lock().unwrap().push((format!("{} {path}", parts.method), parts.headers, bytes));
            "forwarded"
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

/// Starts the proxy on a loopback port from `listen(0)`, in front of `upstream`, with a key and a login key.
pub async fn start_keyed(
    fake: Fake,
    saved: Option<Vec<String>>,
    upstream: &str,
    key: &str,
    login: Option<&str>,
) -> u16 {
    let listener = proxy::listen(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Proxy {
        claims: fake,
        http: reqwest::Client::new(),
        upstream: upstream.into(),
        port,
        login: login.map(str::to_owned),
        key: key.into(),
        saved: RwLock::new(saved),
    };
    tokio::spawn(async move { axum::serve(listener, proxy::app(Arc::new(state))).await.unwrap() });
    port
}

/// Starts the proxy with the test key and no login key.
pub async fn start(fake: Fake, saved: Option<Vec<String>>, upstream: &str) -> u16 {
    start_keyed(fake, saved, upstream, KEY, None).await
}

/// A push through the proxy, with the test key.
pub async fn post(port: u16, path: &str, body: Vec<u8>) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}{path}"))
        .header("content-type", "application/x-git-receive-pack-request")
        .header(KEY_HEADER, KEY)
        .body(body)
        .send()
        .await
        .unwrap()
}

/// Sends raw bytes and returns the answer. The write half stays open until the answer is read, so a reset is not an error.
pub async fn raw(port: u16, request: &[u8]) -> String {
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

/// A raw POST with a `Content-Length` head and the test key. The body may be larger than the proxy reads.
pub fn raw_post(port: u16, path: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{KEY_HEADER}: {KEY}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}
