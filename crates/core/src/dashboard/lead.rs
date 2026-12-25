//! Lead time: from the start of an issue to the merge of the pull request that closes it.

use std::{cmp::Reverse, collections::HashSet};

use indexmap::IndexMap;
use serde::Serialize;

use crate::{
    Millis,
    pull_request::{IssueLink, TrackedPullRequest},
    repos::TrackedRepo,
    span::Span,
    stats::percentile,
};

const STEPS: usize = 24;
const MOST_SLOW: usize = 5;

#[derive(Debug, Serialize)]
struct Levels<T> {
    p50: T,
    p95: T,
    p99: T,
}

type Time = Option<Millis>;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeadTimes<'a> {
    issues: usize,
    merged_prs: usize,
    linked_prs: usize,
    current: Levels<Time>,
    previous: Levels<Time>,
    line: Levels<Vec<Time>>,
    slowest: Vec<&'a IssueLink>,
}

fn lead_time(link: &IssueLink) -> Millis {
    link.merged_at - link.created_at
}

impl Levels<Time> {
    fn new(links: &[&IssueLink]) -> Self {
        let mut times: Vec<_> = links.iter().map(|link| lead_time(link)).collect();
        times.sort_unstable();
        Self { p50: percentile(&times, 50), p95: percentile(&times, 95), p99: percentile(&times, 99) }
    }
}

/// Each issue counts once, at the first merge that closes it.
fn first_merges<'a>(links: &[&'a IssueLink]) -> impl Iterator<Item = &'a IssueLink> {
    let mut first: IndexMap<&str, &IssueLink> = IndexMap::new();
    for &link in links {
        let known = first.entry(&link.url).or_insert(link);
        if link.merged_at < known.merged_at {
            *known = link;
        }
    }
    first.into_values()
}

impl<'a> LeadTimes<'a> {
    /// `links` must hold the links of all repos, not only of `repos`.
    pub fn new(prs: &[&TrackedPullRequest], repos: &[&TrackedRepo], links: &[&'a IssueLink], span: &Span) -> Self {
        let shown: HashSet<_> = repos.iter().map(|r| r.name.as_str()).collect();
        // An issue that is newer than the merge was linked later, so it has no lead time.
        let done: Vec<_> =
            first_merges(links).filter(|l| shown.contains(l.repo.as_str()) && l.merged_at >= l.created_at).collect();
        let between = |from: f64, to: f64| -> Vec<&'a IssueLink> {
            done.iter().filter(|l| l.merged_at as f64 > from && l.merged_at as f64 <= to).copied().collect()
        };
        let mut current = between(span.start as f64, span.end as f64);
        let previous = between(span.previous_start() as f64, span.start as f64);
        let line: Vec<_> =
            span.points(STEPS).into_iter().map(|t| Levels::new(&between(t - span.trail as f64, t))).collect();

        let linked: HashSet<_> = links.iter().map(|l| (l.repo.as_str(), l.pr)).collect();
        let merged: Vec<_> = prs.iter().filter(|p| p.pr.merged_at.is_some_and(|at| span.holds(at))).collect();
        let (issues, levels) = (current.len(), Levels::new(&current));
        current.sort_by_key(|link| Reverse(lead_time(link)));
        current.truncate(MOST_SLOW);
        Self {
            issues,
            merged_prs: merged.len(),
            linked_prs: merged.iter().filter(|p| linked.contains(&(p.pr.repo.as_str(), p.pr.number))).count(),
            current: levels,
            previous: Levels::new(&previous),
            line: Levels {
                p50: line.iter().map(|l| l.p50).collect(),
                p95: line.iter().map(|l| l.p95).collect(),
                p99: line.iter().map(|l| l.p99).collect(),
            },
            slowest: current,
        }
    }
}
