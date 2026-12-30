mod common;

use common::{
    Fake, KEY, KEY_HEADER, NEW, OLD, RECEIVE, pkt, post, push_body, raw, raw_post, report_text, start, start_keyed,
    upstream,
};
use mergefloor_claims_client::gate::Unavailable;
use mergefloor_claims_client::proxy;
use reqwest::Method;

const DOWN: &str = "MergeFloor Claims does not answer, so this push was stopped. Try again in a minute.";

/// One request with extra headers. The body may be empty.
async fn send(port: u16, method: Method, path: &str, headers: &[(&str, &str)], body: Vec<u8>) -> reqwest::Response {
    let mut request = reqwest::Client::new().request(method, format!("http://127.0.0.1:{port}{path}")).body(body);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.send().await.unwrap()
}

/// Reads a push answer that failed before its command list. It is 200 with one band 3 packet. Returns the body as text.
async fn band_three(answer: reqwest::Response) -> String {
    assert_eq!(answer.status(), 200);
    let bytes = answer.bytes().await.unwrap();
    assert_eq!(bytes[4], 3, "band 3 expected");
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn the_listener_binds_loopback_on_the_given_port() {
    let listener = proxy::listen(0).await.unwrap();
    assert_eq!(listener.local_addr().unwrap().ip().to_string(), "127.0.0.1");
}

#[tokio::test]
async fn a_refused_push_gets_a_plain_report_and_upstream_gets_nothing() {
    let (up, seen) = upstream().await;
    let fake = Fake { refuse: Some("claimed by another session".into()), ..Fake::default() };
    let port = start(fake, None, &up).await;
    let answer = post(port, RECEIVE, push_body(&["refs/heads/a", "refs/heads/b"], "report-status")).await;
    assert_eq!(answer.status(), 200);
    let text = report_text(&answer.bytes().await.unwrap(), false);
    let told = "claimed by another session (trace code ";
    assert!(text.starts_with(&format!("unpack ok\nng refs/heads/a {told}")), "{text}");
    assert!(text.contains(&format!("\nng refs/heads/b {told}")), "{text}");
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_refusal_with_side_band_is_sent_in_band_one() {
    let (up, _seen) = upstream().await;
    let fake = Fake { refuse: Some("claimed by another session".into()), ..Fake::default() };
    let port = start(fake, None, &up).await;
    let answer = post(port, RECEIVE, push_body(&["refs/heads/a"], "report-status side-band-64k")).await;
    let bytes = answer.bytes().await.unwrap();
    assert_eq!(bytes[4], 1, "band 1 expected");
    let text = report_text(&bytes, true);
    assert!(text.starts_with("unpack ok\nng refs/heads/a claimed by another session (trace code "), "{text}");
}

#[tokio::test]
async fn an_allowed_push_is_checked_once_and_forwarded_without_the_claim_header() {
    let (up, seen) = upstream().await;
    let fake = Fake::default();
    let checks = fake.seen.clone();
    let port = start(fake, None, &up).await;
    let answer = send(
        port,
        Method::POST,
        RECEIVE,
        &[("content-type", "application/x-git-receive-pack-request"), ("x-claim", "mfc_t"), (KEY_HEADER, KEY)],
        push_body(&["refs/heads/a"], "report-status"),
    )
    .await;
    assert_eq!(answer.text().await.unwrap(), "forwarded");
    let checks = checks.lock().unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].2.as_deref(), Some("mfc_t"));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "POST /o/r.git/git-receive-pack");
    assert!(!seen[0].1.contains_key("x-claim"));
    assert!(!seen[0].1.contains_key(KEY_HEADER));
}

#[tokio::test]
async fn an_empty_probe_makes_no_claim_check_and_only_its_four_bytes_go_upstream() {
    let (up, seen) = upstream().await;
    let fake = Fake { refuse: Some("claimed by another session".into()), ..Fake::default() };
    let log = fake.seen.clone();
    let port = start(fake, None, &up).await;
    let command = pkt(&format!("{OLD} {NEW} refs/heads/main\0report-status\n"));
    let body = [b"0000".as_slice(), command.as_bytes()].concat();
    let answer = post(port, RECEIVE, body).await;
    assert_eq!(answer.text().await.unwrap(), "forwarded");
    assert!(log.lock().unwrap().is_empty());
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].2, b"0000");
}

#[tokio::test]
async fn the_info_refs_get_keeps_its_query() {
    let (up, seen) = upstream().await;
    let port = start(Fake::default(), None, &up).await;
    let answer =
        send(port, Method::GET, "/o/r.git/info/refs?service=git-receive-pack", &[(KEY_HEADER, KEY)], Vec::new()).await;
    assert_eq!(answer.status(), 200);
    assert_eq!(seen.lock().unwrap()[0].0, "GET /o/r.git/info/refs?service=git-receive-pack");
}

#[tokio::test]
async fn while_the_service_is_down_a_listed_repo_is_refused_and_an_unlisted_one_passes() {
    let (up, seen) = upstream().await;
    let fake = Fake { cause: Some(Unavailable::Down), ..Fake::default() };
    let log = fake.seen.clone();
    let port = start(fake, Some(vec!["o/r".into()]), &up).await;
    let answer = post(port, RECEIVE, push_body(&["refs/heads/a"], "report-status")).await;
    let text = report_text(&answer.bytes().await.unwrap(), false);
    assert!(text.contains(DOWN), "{text}");
    assert!(seen.lock().unwrap().is_empty());

    let other =
        start(Fake { cause: Some(Unavailable::Down), ..Fake::default() }, Some(vec!["o/other".into()]), &up).await;
    let answer = post(other, RECEIVE, push_body(&["refs/heads/a"], "report-status")).await;
    assert_eq!(answer.text().await.unwrap(), "forwarded");
    assert_eq!(log.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn without_a_saved_list_the_refusal_names_the_login_and_says_not_known_yet() {
    let (up, _seen) = upstream().await;
    let fake = Fake { cause: Some(Unavailable::Login), ..Fake::default() };
    let port = start(fake, None, &up).await;
    let answer = post(port, RECEIVE, push_body(&["refs/heads/a"], "report-status")).await;
    let text = report_text(&answer.bytes().await.unwrap(), false);
    assert!(
        text.contains(
            "The login key of MergeFloor Claims is missing or was refused. Run `mergefloor login`. It is not known yet if this repo uses pull request claims."
        ),
        "{text}"
    );
    assert!(!text.contains("saved repo list") && !text.contains("enabled"), "{text}");
}

/// A refusal case: method, path, extra headers, and the text the answer must hold.
type Case<'a> = (Method, &'a str, &'a [(&'a str, &'a str)], &'a str);

#[tokio::test]
async fn requests_outside_the_routes_or_with_an_origin_get_403_and_no_upstream_request() {
    let (up, seen) = upstream().await;
    let fake = Fake::default();
    let log = fake.seen.clone();
    let port = start(fake, None, &up).await;
    let route = "Only git push over HTTP is accepted";
    let cases: [Case<'_>; 6] = [
        (Method::GET, "/o/r.git/info/refs?service=git-receive-pack2", &[], route),
        (Method::POST, "/o/r.git/info/refs?service=git-receive-pack", &[], route),
        (Method::GET, RECEIVE, &[], route),
        (Method::POST, "/o/r.git/git-receive-pack?x=1", &[], route),
        (Method::POST, "/o/r.git/git-upload-pack", &[], route),
        (Method::POST, RECEIVE, &[("origin", "http://evil.example")], "Requests from a browser are not accepted"),
    ];
    for (method, path, extra, expected) in cases {
        let mut headers = vec![(KEY_HEADER, KEY)];
        headers.extend_from_slice(extra);
        let answer = send(port, method, path, &headers, push_body(&["refs/heads/a"], "report-status")).await;
        assert_eq!(answer.status(), 403, "{path}");
        let text = answer.text().await.unwrap();
        assert!(text.contains(expected), "{path}: {text}");
    }
    let encoded = [(KEY_HEADER, KEY), ("content-encoding", "gzip")];
    let text =
        band_three(send(port, Method::POST, RECEIVE, &encoded, push_body(&["refs/heads/a"], "report-status")).await)
            .await;
    assert!(text.contains("A compressed push is not accepted"), "{text}");
    assert!(seen.lock().unwrap().is_empty());
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_wrong_host_gets_403_and_names_the_loopback_port() {
    let (up, seen) = upstream().await;
    let port = start(Fake::default(), None, &up).await;
    let request = format!(
        "GET /o/r.git/info/refs?service=git-receive-pack HTTP/1.1\r\nHost: example.com\r\n{KEY_HEADER}: {KEY}\r\nConnection: close\r\n\r\n"
    );
    let answer = raw(port, request.as_bytes()).await;
    assert!(answer.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{answer}");
    assert!(answer.contains(&format!("127.0.0.1:{port}")), "{answer}");
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_missing_or_wrong_key_gets_403_on_both_routes_and_no_upstream_request() {
    let (up, seen) = upstream().await;
    let fake = Fake::default();
    let log = fake.seen.clone();
    let port = start(fake, None, &up).await;
    let none: &[(&str, &str)] = &[];
    let wrong: &[(&str, &str)] = &[(KEY_HEADER, "wrong-key")];
    for headers in [none, wrong] {
        for (method, path) in [(Method::GET, "/o/r.git/info/refs?service=git-receive-pack"), (Method::POST, RECEIVE)] {
            let answer = send(port, method, path, headers, push_body(&["refs/heads/a"], "report-status")).await;
            assert_eq!(answer.status(), 403, "{path}");
            let text = answer.text().await.unwrap();
            assert!(text.contains("mergefloor proxy install"), "{text}");
            assert!(!text.contains(KEY), "{text}");
        }
    }
    assert!(seen.lock().unwrap().is_empty());
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_empty_proxy_key_refuses_every_request() {
    let (up, seen) = upstream().await;
    let port = start_keyed(Fake::default(), None, &up, "", None).await;
    let answer =
        send(port, Method::POST, RECEIVE, &[(KEY_HEADER, "")], push_body(&["refs/heads/a"], "report-status")).await;
    assert_eq!(answer.status(), 403);
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dot_segments_and_encoded_names_are_refused_on_both_routes() {
    let (up, seen) = upstream().await;
    let fake = Fake { cause: Some(Unavailable::Down), ..Fake::default() };
    let log = fake.seen.clone();
    let port = start(fake, Some(vec!["o/r".into()]), &up).await;
    let body = push_body(&["refs/heads/a"], "report-status");
    let cases = [
        ("GET", "/./r/info/refs?service=git-receive-pack"),
        ("GET", "/o/r%65po/info/refs?service=git-receive-pack"),
        ("GET", "/o/../info/refs?service=git-receive-pack"),
        ("POST", "/./r/git-receive-pack"),
        ("POST", "/o/r%65po/git-receive-pack"),
        ("POST", "/o/../git-receive-pack"),
    ];
    for (method, path) in cases {
        let payload = if method == "POST" { body.clone() } else { Vec::new() };
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{KEY_HEADER}: {KEY}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        let request = [head.as_bytes(), &payload].concat();
        let answer = raw(port, &request).await;
        assert!(answer.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{path}: {answer}");
        assert!(answer.contains("The repo path must be owner/repo"), "{path}: {answer}");
    }
    assert!(seen.lock().unwrap().is_empty());
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_refused_push_without_report_status_is_403_with_the_reason() {
    let (up, seen) = upstream().await;
    let fake = Fake { refuse: Some("claimed by another session".into()), ..Fake::default() };
    let port = start(fake, None, &up).await;
    let answer = post(port, RECEIVE, push_body(&["refs/heads/a"], "")).await;
    assert_eq!(answer.status(), 403);
    let text = answer.text().await.unwrap();
    assert!(text.starts_with("The push was refused: claimed by another session (trace code "), "{text}");
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_unreachable_upstream_gets_502_with_the_cause_and_no_login_key() {
    let port = start_keyed(Fake::default(), None, "http://127.0.0.1:1", KEY, Some("LOGIN-SECRET-123")).await;
    let answer =
        send(port, Method::GET, "/o/r.git/info/refs?service=git-receive-pack", &[(KEY_HEADER, KEY)], Vec::new()).await;
    assert_eq!(answer.status(), 502);
    let text = answer.text().await.unwrap();
    assert!(text.starts_with("GitHub does not answer: "), "{text}");
    assert!(!text.contains("LOGIN-SECRET-123"), "{text}");
}

#[tokio::test]
async fn an_unreachable_upstream_on_the_push_route_is_reported_in_the_report() {
    let port = start_keyed(Fake::default(), None, "http://127.0.0.1:1", KEY, None).await;
    let answer = post(port, RECEIVE, push_body(&["refs/heads/a"], "report-status")).await;
    let text = report_text(&answer.bytes().await.unwrap(), false);
    assert!(text.contains("ng refs/heads/a GitHub does not answer"), "{text}");
    let answer = post(port, RECEIVE, push_body(&["refs/heads/a"], "")).await;
    assert_eq!(answer.status(), 502, "without report-status the status names the failure");
    let text = answer.text().await.unwrap();
    assert!(text.starts_with("GitHub does not answer: "), "{text}");
}

#[tokio::test]
async fn an_early_ended_push_gets_a_band_three_answer_that_says_not_complete() {
    let (up, seen) = upstream().await;
    let port = start(Fake::default(), None, &up).await;
    let body = push_body(&["refs/heads/a"], "report-status");
    let partial = &body[..body.len() - 4];
    let answer = raw(port, &raw_post(port, RECEIVE, partial)).await;
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    assert!(
        answer.contains("The push request ended before the end of its list of branches and tags. Run the push again."),
        "{answer}"
    );
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn malformed_push_bodies_get_a_band_three_answer_and_no_upstream_request() {
    let (up, seen) = upstream().await;
    let fake = Fake::default();
    let log = fake.seen.clone();
    let port = start(fake, None, &up).await;
    let bodies = [
        (format!("{}0000", pkt("push-cert\0report-status\n")), "A signed push is not accepted"),
        (format!("{}0000", pkt("not a command\n")), "could not read the list of branches and tags"),
        (format!("{}0000", pkt("shallow not-a-sha\n")), "could not read the list of branches and tags"),
    ];
    for (body, reason) in bodies {
        let text = band_three(post(port, RECEIVE, body.into_bytes()).await).await;
        assert!(text.contains(reason), "{text}");
    }
    assert!(seen.lock().unwrap().is_empty());
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn more_than_one_mebibyte_of_commands_gets_a_band_three_answer_that_names_the_limit() {
    let (up, seen) = upstream().await;
    let port = start(Fake::default(), None, &up).await;
    let line = pkt(&format!("{OLD} {NEW} refs/heads/x\n"));
    let body = line.repeat((1 << 20) / line.len() + 2).into_bytes();
    let text = band_three(post(port, RECEIVE, body).await).await;
    assert!(text.contains("1 MiB") && text.contains("Push fewer of them at a time."), "{text}");
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_shallow_line_passes_and_the_check_gets_only_the_refs() {
    let (up, seen) = upstream().await;
    let fake = Fake::default();
    let log = fake.seen.clone();
    let port = start(fake, None, &up).await;
    let body = format!(
        "{}{}0000",
        pkt(&format!("shallow {OLD}\n")),
        pkt(&format!("{OLD} {NEW} refs/heads/x\0report-status\n"))
    );
    let answer = post(port, RECEIVE, body.into_bytes()).await;
    assert_eq!(answer.text().await.unwrap(), "forwarded");
    assert_eq!(log.lock().unwrap()[0].1, ["refs/heads/x"]);
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_refused_route_with_a_large_body_still_gets_its_full_403() {
    let (up, seen) = upstream().await;
    let port = start(Fake::default(), None, &up).await;
    let mut body = push_body(&["refs/heads/a"], "report-status");
    body.extend(vec![0u8; 2 << 20]);
    let answer = raw(port, &raw_post(port, "/o/r.git/other", &body)).await;
    assert!(answer.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{}", &answer[..answer.len().min(200)]);
    assert!(answer.contains("Only git push over HTTP is accepted"));
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_malformed_push_with_a_large_body_still_gets_its_full_answer() {
    let (up, seen) = upstream().await;
    let port = start(Fake::default(), None, &up).await;
    let mut body = pkt("not a command\n").into_bytes();
    body.extend(vec![0u8; 2 << 20]);
    let answer = raw(port, &raw_post(port, RECEIVE, &body)).await;
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{}", &answer[..answer.len().min(200)]);
    assert!(answer.contains("The proxy could not read the list of branches and tags of the push"));
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_probe_gets_a_band_three_answer_with_the_reason() {
    let port = start(Fake::default(), None, "http://127.0.0.1:1").await;
    let text = band_three(post(port, RECEIVE, b"0000".to_vec()).await).await;
    assert!(text.contains("GitHub does not answer: "), "{text}");
}

#[tokio::test]
async fn a_login_that_github_refuses_gives_the_next_step_on_both_routes() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(|| async { axum::http::StatusCode::UNAUTHORIZED });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let port = start(Fake::default(), None, &up).await;
    let answer =
        send(port, Method::GET, "/o/r.git/info/refs?service=git-receive-pack", &[(KEY_HEADER, KEY)], Vec::new()).await;
    assert_eq!(answer.status(), 403);
    let text = answer.text().await.unwrap();
    assert!(text.contains("gh auth login"), "{text}");
    let answer = post(port, RECEIVE, push_body(&["refs/heads/a"], "report-status")).await;
    let text = report_text(&answer.bytes().await.unwrap(), false);
    assert!(text.contains("ng refs/heads/a GitHub refused the login"), "{text}");
}
