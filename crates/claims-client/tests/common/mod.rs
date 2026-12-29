//! Helpers of the git tests: a `git http-backend` server, git with its own config, and a fake claim service.
#![allow(dead_code, reason = "each test file uses a part of these helpers")]

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use mergefloor_claims_client::gate::{Claims, Unavailable, Verdict};
use mergefloor_claims_client::proxy::{self, Proxy};
use tokio::io::AsyncWriteExt;

pub const TOKEN: &str = "mfc_test";
/// The branch that the fake service locks. Other branches pass without a token.
pub const LOCKED: &str = "refs/heads/main";

/// One check: the refs and the claim token that came with them.
pub type Check = (Vec<String>, Option<String>);

/// The fake claim service. It refuses a push that names `LOCKED` unless it carries `TOKEN`.
#[derive(Clone, Default)]
pub struct Locked {
    pub checks: Arc<Mutex<Vec<Check>>>,
}

impl Claims for Locked {
    async fn check(&self, _: &str, refs: &[String], token: Option<&str>) -> Result<Verdict, Unavailable> {
        self.checks.lock().unwrap().push((refs.to_vec(), token.map(str::to_owned)));
        if refs.iter().any(|r| r == LOCKED) && token != Some(TOKEN) {
            return Ok(Verdict::Refused("claimed by another session".to_owned()));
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
    pub seen: Seen,
    pub claims: Locked,
}

impl Rig {
    pub fn work(&self) -> PathBuf {
        self.dir.join("work")
    }

    pub fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    /// Runs git in `cwd` with this test's own HOME and config.
    pub async fn git(&self, cwd: &Path, args: &[&str]) -> Output {
        git_command(cwd, &self.home()).args(args).output().await.unwrap()
    }

    /// Writes `size` bytes of random data to `file` in `cwd`, commits it and returns the commit id.
    /// Random data does not compress, so the pack is as big as the data.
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

/// Starts the backend and the proxy, and makes an empty bare repo `o/r` and an empty work repo.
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
    let backend = Arc::new(Backend { root: dir.join("server"), home, seen: seen.clone() });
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
        saved: std::sync::RwLock::new(None),
    };
    tokio::spawn(async move { axum::serve(listener, proxy::app(Arc::new(state))).await.unwrap() });

    Rig {
        dir,
        bare,
        backend_url: format!("http://127.0.0.1:{backend_port}/o/r.git"),
        proxy_url: format!("http://127.0.0.1:{proxy_port}/o/r.git"),
        seen,
        claims,
    }
}
