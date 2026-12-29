//! Real `git push` runs through the proxy and is refused. Git must show the reason, and the server must get no push.

mod common;

use common::{LOCKED, TOKEN, receive_posts, rig, stderr};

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
    let extra = format!("http.extraHeader=X-Claim: {TOKEN}");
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
