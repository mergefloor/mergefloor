//! Real `git push` runs through the proxy to a real `git http-backend`.
//! Pushes that pass must carry the claim token to the proxy, and it must never reach the server.
//! Pushes that are refused must show the reason, and the server must get no push.

mod common;

use common::{KEY, KEY_HEADER, LOCKED, OLD, TOKEN, pkt, receive_posts, rig, stderr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_without_a_claim_passes_without_a_token() {
    let rig = rig("no-claim").await;
    let commit = rig.commit(&rig.work(), "data.bin", 1024, 7).await;
    let push = rig.git(&rig.work(), &["push", &rig.proxy_url, "HEAD:refs/heads/free"]).await;
    assert!(push.status.success(), "{}", stderr(&push));
    assert_eq!(rig.server_ref("refs/heads/free").await.as_deref(), Some(commit.as_str()));
    let checks = rig.claims.checks.lock().unwrap().clone();
    assert_eq!(checks, [(vec!["refs/heads/free".to_string()], None::<String>)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nine_mb_push_with_a_token_passes_and_the_token_stays_home() {
    let rig = rig("nine-mb").await;
    let commit = rig.commit(&rig.work(), "data.bin", 9 * 1024 * 1024, 11).await;
    // Git reads the URL section of the proxy over the generic `http.extraHeader`, so the token goes in that section.
    let extra = format!("http.{}.extraHeader=X-Claim: {TOKEN}", rig.proxy_root);
    let push = rig.git(&rig.work(), &["-c", extra.as_str(), "push", &rig.proxy_url, &format!("HEAD:{LOCKED}")]).await;
    assert!(push.status.success(), "{}", stderr(&push));
    assert_eq!(rig.server_ref(LOCKED).await.as_deref(), Some(commit.as_str()));
    // The empty `0000` probe makes no claim check. The pack POST makes exactly one.
    assert_eq!(rig.claims.checks.lock().unwrap().len(), 1);
    let last = rig.claims.checks.lock().unwrap().last().cloned();
    assert_eq!(last.map(|(_, token)| token), Some(Some(TOKEN.to_owned())));
    // Git sends an empty `0000` probe POST before a body larger than http.postBuffer, then the pack.
    assert!(receive_posts(&rig.seen) >= 1);
    let seen = rig.seen.lock().unwrap();
    assert!(seen.iter().any(|(path, _)| path.ends_with("info/refs")), "the GET reached the server");
    for (path, headers) in seen.iter() {
        assert!(headers.get("x-claim").is_none(), "x-claim reached the server on {path}");
        assert!(headers.get(KEY_HEADER).is_none(), "proxy key reached the server on {path}");
        assert!(
            headers.values().all(|value| !value.as_bytes().windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes())),
            "token reached the server on {path}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_in_one_worktree_passes_and_a_second_worktree_without_it_is_refused() {
    let rig = rig("worktree").await;
    let work = rig.work();
    assert!(rig.git(&work, &["config", "extensions.worktreeConfig", "true"]).await.status.success());
    rig.commit(&work, "data.bin", 1024, 21).await;
    // Git copies worktree config into a worktree added later, so the token goes in after `worktree add`.
    let second = rig.dir.join("second");
    let added = rig.git(&work, &["worktree", "add", "-q", "-b", "other", second.to_str().unwrap()]).await;
    assert!(added.status.success(), "{}", stderr(&added));
    rig.commit(&second, "second.bin", 512, 22).await;
    let key = format!("http.{}.extraHeader", rig.proxy_url);
    let value = format!("X-Claim: {TOKEN}");
    let set = rig.git(&work, &["config", "--worktree", key.as_str(), value.as_str()]).await;
    assert!(set.status.success(), "{}", stderr(&set));

    let first = rig.git(&work, &["push", &rig.proxy_url, &format!("HEAD:{LOCKED}")]).await;
    assert!(first.status.success(), "{}", stderr(&first));
    let refused = rig.git(&second, &["push", &rig.proxy_url, &format!("HEAD:{LOCKED}")]).await;
    assert!(!refused.status.success());
    assert!(stderr(&refused).contains("claimed by another session"), "{}", stderr(&refused));
    let last = rig.claims.checks.lock().unwrap().last().cloned();
    assert_eq!(last.map(|(_, token)| token), Some(None));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_from_a_shallow_clone_passes() {
    let rig = rig("shallow").await;
    let base = rig.commit(&rig.work(), "data.bin", 1024, 31).await;
    let seeded = rig.git(&rig.work(), &["push", rig.bare.to_str().unwrap(), "HEAD:refs/heads/free"]).await;
    assert!(seeded.status.success(), "{}", stderr(&seeded));

    let clone = rig.dir.join("shallow");
    let cloned = rig
        .git(&rig.dir, &["clone", "-q", "--depth", "1", "--branch", "free", &rig.backend_url, clone.to_str().unwrap()])
        .await;
    assert!(cloned.status.success(), "{}", stderr(&cloned));
    let next = rig.commit(&clone, "next.bin", 1024, 32).await;

    let push = rig.git(&clone, &["push", &rig.proxy_url, "HEAD:refs/heads/free"]).await;
    assert!(push.status.success(), "{}", stderr(&push));
    assert_eq!(rig.server_ref("refs/heads/free").await.as_deref(), Some(next.as_str()));
    assert_eq!(rig.claims.checks.lock().unwrap()[0].0, ["refs/heads/free"]);
    assert_ne!(base, next);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_hundred_refs_in_one_push_make_one_check_and_one_upstream_post() {
    let rig = rig("many-refs").await;
    let commit = rig.commit(&rig.work(), "data.bin", 1024, 41).await;
    let refspecs: Vec<String> = (0..100).map(|i| format!("HEAD:refs/heads/free-{i}")).collect();
    let mut args = vec!["push", rig.proxy_url.as_str()];
    args.extend(refspecs.iter().map(String::as_str));
    let push = rig.git(&rig.work(), &args).await;
    assert!(push.status.success(), "{}", stderr(&push));
    let (checks, refs) = {
        let checks = rig.claims.checks.lock().unwrap();
        (checks.len(), checks.first().map_or(0, |(refs, _)| refs.len()))
    };
    assert_eq!(checks, 1);
    assert_eq!(refs, 100);
    assert_eq!(receive_posts(&rig.seen), 1);
    assert_eq!(rig.server_ref("refs/heads/free-99").await.as_deref(), Some(commit.as_str()));
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_goes_direct_when_the_push_rule_points_at_the_proxy() {
    let rig = rig("fetch").await;
    rig.commit(&rig.work(), "data.bin", 1024, 51).await;
    let seeded = rig.git(&rig.work(), &["push", rig.bare.to_str().unwrap(), "HEAD:refs/heads/free"]).await;
    assert!(seeded.status.success(), "{}", stderr(&seeded));

    let clone = rig.dir.join("clone");
    let cloned = rig.git(&rig.dir, &["clone", "-q", &rig.backend_url, clone.to_str().unwrap()]).await;
    assert!(cloned.status.success(), "{}", stderr(&cloned));
    // The push rule points at a port with no listener. A fetch that used it would fail.
    let unused_port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let rule = format!("url.http://{unused_port}/o/r.git.pushInsteadOf");
    let set = rig.git(&clone, &["config", rule.as_str(), &rig.backend_url]).await;
    assert!(set.status.success(), "{}", stderr(&set));

    let fetched = rig.git(&clone, &["fetch", "-q", "origin"]).await;
    assert!(fetched.status.success(), "{}", stderr(&fetched));
    assert!(rig.claims.checks.lock().unwrap().is_empty());
    assert_eq!(receive_posts(&rig.seen), 0);
}

/// Pushes one commit of `size` bytes to the locked branch without a token, and checks the refusal.
async fn refused_push(name: &str, size: usize, seed: u64) {
    let rig = rig(name).await;
    rig.commit(&rig.work(), "data.bin", size, seed).await;
    let push = rig.git(&rig.work(), &["push", &rig.proxy_url, &format!("HEAD:{LOCKED}")]).await;
    assert!(!push.status.success());
    assert!(stderr(&push).contains("claimed by another session"), "{}", stderr(&push));
    assert_eq!(rig.server_ref(LOCKED).await, None);
    // Only the empty `0000` probe may reach the server, and git sends it for bodies over http.postBuffer (1 MiB).
    assert!(receive_posts(&rig.seen) <= usize::from(size > 1024 * 1024));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_small_push_shows_the_reason_and_the_server_gets_no_push() {
    refused_push("refused-small", 1024, 81).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_nine_mb_push_shows_the_reason_and_the_server_gets_no_push() {
    refused_push("refused-nine-mb", 9 * 1024 * 1024, 82).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_refs_with_one_locked_are_checked_together_and_neither_lands() {
    let rig = rig("two-refs").await;
    rig.commit(&rig.work(), "data.bin", 1024, 71).await;
    let push = rig.git(&rig.work(), &["push", &rig.proxy_url, "HEAD:refs/heads/free", &format!("HEAD:{LOCKED}")]).await;
    assert!(!push.status.success());
    assert!(stderr(&push).contains("claimed by another session"), "{}", stderr(&push));
    assert_eq!(rig.server_ref("refs/heads/free").await, None);
    assert_eq!(rig.server_ref(LOCKED).await, None);
    let mut refs = rig.claims.checks.lock().unwrap().last().cloned().unwrap().0;
    refs.sort();
    assert_eq!(refs, ["refs/heads/free", LOCKED]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_force_push_passes_with_a_token_and_a_delete_without_one_is_refused() {
    let rig = rig("force-and-delete").await;
    let work = rig.work();
    // Git reads the URL section of the proxy over the generic `http.extraHeader`, so the token goes in that section.
    let extra = format!("http.{}.extraHeader=X-Claim: {TOKEN}", rig.proxy_root);
    let base = rig.commit(&work, "a.bin", 1024, 61).await;
    let first = rig.git(&work, &["-c", extra.as_str(), "push", &rig.proxy_url, &format!("HEAD:{LOCKED}")]).await;
    assert!(first.status.success(), "{}", stderr(&first));
    rig.commit(&work, "b.bin", 1024, 62).await;
    let second = rig.git(&work, &["-c", extra.as_str(), "push", &rig.proxy_url, &format!("HEAD:{LOCKED}")]).await;
    assert!(second.status.success(), "{}", stderr(&second));

    // Going back to `base` and committing again makes the next push a non-fast-forward.
    assert!(rig.git(&work, &["reset", "-q", "--hard", base.as_str()]).await.status.success());
    let forced = rig.commit(&work, "c.bin", 1024, 63).await;
    let push = rig.git(&work, &["-c", extra.as_str(), "push", "-f", &rig.proxy_url, &format!("HEAD:{LOCKED}")]).await;
    assert!(push.status.success(), "{}", stderr(&push));
    assert_eq!(rig.server_ref(LOCKED).await.as_deref(), Some(forced.as_str()));
    let last = rig.claims.checks.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last, (vec![LOCKED.to_string()], Some(TOKEN.to_string())));

    let delete = rig.git(&work, &["push", &rig.proxy_url, &format!(":{LOCKED}")]).await;
    assert!(!delete.status.success());
    assert!(stderr(&delete).contains("claimed by another session"), "{}", stderr(&delete));
    assert_eq!(rig.server_ref(LOCKED).await.as_deref(), Some(forced.as_str()));
    let last = rig.claims.checks.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last, (vec![LOCKED.to_string()], None));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_over_one_mebibyte_of_commands_fails_with_the_reason() {
    let rig = rig("command-list-too-large").await;
    rig.commit(&rig.work(), "data.bin", 1024, 101).await;
    let part = "a".repeat(200);
    let refspecs: Vec<String> = (0..1800).map(|i| format!("HEAD:refs/heads/{i:04}/{part}/{part}/{part}")).collect();
    let mut args = vec!["push", rig.proxy_url.as_str()];
    args.extend(refspecs.iter().map(String::as_str));
    let push = rig.git(&rig.work(), &args).await;
    assert!(!push.status.success());
    assert!(stderr(&push).contains("Push fewer of them at a time"), "{}", stderr(&push));
    // The command list never completed, so no claim check ran and only the empty probe may reach the server.
    assert!(rig.claims.checks.lock().unwrap().is_empty());
    assert!(receive_posts(&rig.seen) <= 1);
}

/// A GitHub stand-in. It answers the ref advertisement to a GET, and drops every POST without an answer.
async fn github_that_drops_the_push() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let advert = format!(
        "{}0000{}0000",
        pkt("# service=git-receive-pack\n"),
        pkt(&format!("{OLD} capabilities^{{}}\0report-status side-band-64k\n"))
    );
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            let advert = advert.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    let mut byte = [0u8];
                    if stream.read_exact(&mut byte).await.is_err() {
                        return;
                    }
                    head.push(byte[0]);
                }
                if head.starts_with(b"GET ") {
                    let answer = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/x-git-receive-pack-advertisement\r\nConnection: close\r\n\r\n{advert}"
                    );
                    let _ = stream.write_all(answer.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            });
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_fails_with_the_reason_when_github_drops_the_push() {
    let rig = rig("github-gone").await;
    rig.commit(&rig.work(), "data.bin", 1024, 91).await;
    let github = github_that_drops_the_push().await;
    let port = common::start(common::Fake::default(), None, &github).await;
    let proxy = format!("http://127.0.0.1:{port}/o/r.git");
    let extra = format!("http.http://127.0.0.1:{port}/.extraHeader={KEY_HEADER}: {KEY}");
    let push = rig.git(&rig.work(), &["-c", extra.as_str(), "push", &proxy, "HEAD:refs/heads/free"]).await;
    assert!(!push.status.success());
    assert!(stderr(&push).contains("The push may be complete"), "{}", stderr(&push));
    assert!(!stderr(&push).contains("rejected"), "{}", stderr(&push));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claim_token_that_is_not_plain_text_stops_the_push_and_names_the_token() {
    let rig = rig("bad-token").await;
    rig.commit(&rig.work(), "data.bin", 1024, 111).await;
    let extra = format!("http.{}.extraHeader=X-Claim: tü", rig.proxy_root);
    let push = rig.git(&rig.work(), &["-c", extra.as_str(), "push", &rig.proxy_url, &format!("HEAD:{LOCKED}")]).await;
    assert!(!push.status.success());
    assert!(stderr(&push).contains("The claim token in the X-Claim header is not plain text"), "{}", stderr(&push));
    assert!(rig.claims.checks.lock().unwrap().is_empty());
    assert_eq!(rig.server_ref(LOCKED).await, None);
}

#[tokio::test]
async fn an_upload_that_breaks_is_not_reported_as_a_failure_of_github() {
    let (github, _seen) = common::upstream().await;
    let port = common::start(common::Fake::default(), None, &github).await;
    let commands = common::push_body(&["refs/heads/a"], "report-status");
    let head = format!(
        "POST {} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{KEY_HEADER}: {KEY}\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
        common::RECEIVE,
        commands.len()
    );
    // The second chunk has a size that is not a number.
    let request = [head.as_bytes(), commands.as_slice(), b"\r\nzz\r\n".as_slice()].concat();
    let answer = common::raw(port, &request).await;
    assert!(answer.contains("ng refs/heads/a The push request body could not be read"), "{answer}");
    assert!(!answer.contains("GitHub"), "{answer}");
}
