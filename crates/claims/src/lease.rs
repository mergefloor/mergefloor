//! The lease rules. Each function takes `now` in milliseconds, so the tests need no clock.

use mergefloor_claims_api::{Claim, ClaimState};
use serde::{Deserialize, Serialize};

use crate::error::Error;

/// A lease lasts this long, until a renew or an allowed push extends it.
pub const LEASE_MS: i64 = 30 * 60 * 1000;
/// A claim never lasts longer than this after it starts.
pub const MAX_MS: i64 = 3 * 60 * 60 * 1000;

/// One stored claim. The token is kept only as a hash.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub pr: String,
    pub repo: String,
    pub number: u64,
    pub branch: String,
    pub holder: String,
    pub token_hash: String,
    pub claimed_ms: i64,
    pub expires_ms: i64,
}

/// The time when the claim ends: the lease end, or 3 hours after the claim, whichever is first.
#[must_use]
pub fn ends_ms(entry: &Entry) -> i64 {
    entry.expires_ms.min(entry.claimed_ms.saturating_add(MAX_MS))
}

/// True while the claim still holds the PR.
#[must_use]
pub fn is_live(entry: &Entry, now: i64) -> bool {
    now < ends_ms(entry)
}

/// The lease end after a renew or an allowed push.
#[must_use]
pub fn extended_ms(now: i64) -> i64 {
    now.saturating_add(LEASE_MS)
}

/// True when a new claim is possible: there is no claim, or the current one has ended.
#[must_use]
pub fn can_claim(current: Option<&Entry>, now: i64) -> bool {
    current.is_none_or(|e| !is_live(e, now))
}

/// Renew needs a live claim with the same token.
#[must_use]
pub fn can_renew(current: Option<&Entry>, token_hash: &str, now: i64) -> bool {
    current.is_some_and(|e| is_live(e, now) && e.token_hash == token_hash)
}

/// The result of a release.
#[derive(Debug, PartialEq, Eq)]
pub enum Release {
    /// No live claim. Nothing to do.
    Gone,
    /// The token holder releases its own live claim.
    Mine,
    /// Another session holds a live claim.
    Other,
}

/// Decides a release.
#[must_use]
pub fn release(current: Option<&Entry>, token_hash: &str, now: i64) -> Release {
    match current {
        Some(e) if is_live(e, now) && e.token_hash == token_hash => Release::Mine,
        Some(e) if is_live(e, now) => Release::Other,
        _ => Release::Gone,
    }
}

/// Says who holds the PR, for one caller.
#[must_use]
pub fn state(current: Option<&Entry>, token_hash: Option<&str>, now: i64) -> ClaimState {
    match current {
        Some(e) if is_live(e, now) && token_hash == Some(e.token_hash.as_str()) => ClaimState::Mine,
        Some(e) if is_live(e, now) => ClaimState::Other,
        _ => ClaimState::None,
    }
}

/// The result of a push check for one PR.
#[derive(Debug, PartialEq, Eq)]
pub enum Push {
    /// The caller holds the live claim. The lease is extended.
    Pass,
    /// No live claim.
    NoClaim,
    /// Another session holds a live claim.
    Held,
}

/// Decides a push to a branch with an open PR.
#[must_use]
pub fn push(current: Option<&Entry>, token_hash: Option<&str>, now: i64) -> Push {
    match current {
        Some(e) if is_live(e, now) && token_hash == Some(e.token_hash.as_str()) => Push::Pass,
        Some(e) if is_live(e, now) => Push::Held,
        _ => Push::NoClaim,
    }
}

/// Makes the answer for one claim. Its `expires_at` is the effective end.
///
/// # Errors
///
/// Returns `Error::Time` when a stored time is outside the range of a date.
pub fn view(entry: &Entry) -> Result<Claim, Error> {
    Ok(Claim {
        pr: entry.pr.clone(),
        repo: entry.repo.clone(),
        number: entry.number,
        branch: entry.branch.clone(),
        holder: entry.holder.clone(),
        claimed_at: stamp(entry.claimed_ms)?,
        expires_at: stamp(ends_ms(entry))?,
        ends_at_latest: stamp(entry.claimed_ms.saturating_add(MAX_MS))?,
    })
}

/// Writes a time as RFC 3339 in UTC. A failure is also logged on the span, so an alert can see it.
///
/// # Errors
///
/// Returns `Error::Time` when `ms` is outside the range of a date.
#[tracing::instrument(err(Debug))]
pub fn stamp(ms: i64) -> Result<String, Error> {
    jiff::Timestamp::from_millisecond(ms).map(|t| t.to_string()).map_err(|source| Error::Time { ms, source })
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: i64 = 1_000_000_000;

    fn entry(expires_ms: i64) -> Entry {
        Entry {
            pr: "https://github.com/test-org/app/pull/1".into(),
            repo: "test-org/app".into(),
            number: 1,
            branch: "feature".into(),
            holder: "ada".into(),
            token_hash: "h1".into(),
            claimed_ms: START,
            expires_ms,
        }
    }

    #[test]
    fn a_claim_without_renew_ends_after_30_minutes() {
        let e = entry(START + LEASE_MS);
        assert!(is_live(&e, START + LEASE_MS - 1));
        assert!(!is_live(&e, START + LEASE_MS));
        assert!(can_claim(Some(&e), START + LEASE_MS));
    }

    #[test]
    fn renew_extends_the_lease_by_30_minutes_from_now() {
        let at = START + 20 * 60 * 1000;
        let e = entry(extended_ms(at));
        assert!(is_live(&e, START + 45 * 60 * 1000));
        assert!(!is_live(&e, at + LEASE_MS));
        assert!(can_renew(Some(&e), "h1", at + 1));
    }

    #[test]
    fn renew_never_passes_3_hours_after_the_claim() {
        let mut t = START;
        let mut e = entry(START + LEASE_MS);
        // Renew every 20 minutes. The 3-hour limit must still end the claim.
        while t < START + MAX_MS - 1 {
            t += 20 * 60 * 1000;
            if is_live(&e, t) {
                e.expires_ms = extended_ms(t);
            }
        }
        assert!(is_live(&e, START + MAX_MS - 1));
        assert!(!is_live(&e, START + MAX_MS));
        assert_eq!(ends_ms(&e), START + MAX_MS);
        assert!(!can_renew(Some(&e), "h1", START + MAX_MS));
    }

    #[test]
    fn another_token_never_renews_or_releases_a_live_claim() {
        let e = entry(START + LEASE_MS);
        assert!(!can_renew(Some(&e), "other", START + 1));
        assert_eq!(release(Some(&e), "other", START + 1), Release::Other);
        assert_eq!(release(Some(&e), "h1", START + 1), Release::Mine);
        assert_eq!(release(Some(&e), "h1", START + LEASE_MS), Release::Gone);
    }

    #[test]
    fn push_passes_only_for_the_holder_while_live() {
        let e = entry(START + LEASE_MS);
        assert_eq!(push(Some(&e), Some("h1"), START + 1), Push::Pass);
        assert_eq!(push(Some(&e), Some("x"), START + 1), Push::Held);
        assert_eq!(push(Some(&e), None, START + 1), Push::Held);
        assert_eq!(push(Some(&e), Some("h1"), START + LEASE_MS), Push::NoClaim);
        assert_eq!(push(None, Some("h1"), START), Push::NoClaim);
    }

    #[test]
    fn push_compares_the_token_hash_not_the_holder_name() {
        // The entry holder is "ada". Another token with the same name is still refused.
        let e = entry(START + LEASE_MS);
        assert_eq!(e.holder, "ada");
        assert_eq!(push(Some(&e), Some("h2"), START + 1), Push::Held);
    }

    #[test]
    fn status_reports_mine_other_or_none() {
        let e = entry(START + LEASE_MS);
        assert_eq!(state(Some(&e), Some("h1"), START + 1), ClaimState::Mine);
        assert_eq!(state(Some(&e), None, START + 1), ClaimState::Other);
        assert_eq!(state(Some(&e), Some("h1"), START + LEASE_MS), ClaimState::None);
    }

    #[test]
    fn view_shows_the_effective_end_and_the_3_hour_cap() {
        let e = entry(START + 5 * MAX_MS);
        let c = view(&e).unwrap();
        assert_eq!(c.expires_at, stamp(START + MAX_MS).unwrap());
        assert_eq!(c.ends_at_latest, stamp(START + MAX_MS).unwrap());
        assert_eq!(c.claimed_at, stamp(START).unwrap());
    }

    #[test]
    fn a_stored_time_out_of_range_is_an_error_with_a_source() {
        let mut e = entry(START + LEASE_MS);
        e.claimed_ms = i64::MAX;
        let err = view(&e).unwrap_err();
        assert!(matches!(err, Error::Time { ms: i64::MAX, .. }));
        assert!(std::error::Error::source(&err).is_some());
    }

    #[test]
    fn a_stored_time_out_of_range_is_logged_as_an_error() {
        let file = std::env::temp_dir().join(format!("mergefloor-claims-log-{}", std::process::id()));
        let log = std::fs::File::create(&file).unwrap();
        let subscriber = tracing_subscriber::fmt().with_ansi(false).with_writer(log).finish();
        tracing::subscriber::with_default(subscriber, || stamp(i64::MAX).unwrap_err());
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(text.contains("ERROR") && text.contains("ms=9223372036854775807"), "{text}");
    }
}
