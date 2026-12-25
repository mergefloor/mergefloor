//! The newest events, as on a stock ticker.

use serde::Serialize;

use crate::{Millis, pull_request::TrackedPullRequest};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Opened,
    Merged,
    Closed,
}

#[derive(Debug, Serialize)]
pub struct Event<'a> {
    #[serde(rename = "type")]
    kind: Kind,
    at: Millis,
    repo: &'a str,
    number: u32,
    title: &'a str,
    url: &'a str,
}

/// The newest events until `end`, newest first.
pub fn tape<'a>(prs: &[&'a TrackedPullRequest], end: Millis, limit: usize) -> Vec<Event<'a>> {
    let mut events: Vec<_> = prs
        .iter()
        .flat_map(|TrackedPullRequest { pr, .. }| {
            let last = pr.merged_at.map(|at| (Kind::Merged, at)).or(pr.closed_at.map(|at| (Kind::Closed, at)));
            [Some((Kind::Opened, pr.created_at)), last].into_iter().flatten().map(move |(kind, at)| Event {
                kind,
                at,
                repo: &pr.repo,
                number: pr.number,
                title: &pr.title,
                url: &pr.url,
            })
        })
        .filter(|event| event.at <= end)
        .collect();
    events.sort_by_key(|event| std::cmp::Reverse(event.at));
    events.truncate(limit);
    events
}
