//! How fast the pull requests move.

use serde::Serialize;

use crate::{
    Millis,
    pull_request::TrackedPullRequest,
    span::{Span, hours, is_in},
    stats::median,
};

const LINE_STEPS: usize = 96;
/// Below this count of merges in both periods, a ratio is noise.
const LEAST_MERGES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Stalled,
    Slowing,
    Steady,
    Faster,
    Quiet,
}

impl Status {
    #[must_use]
    pub fn new(merged: usize, previous: usize, open: usize) -> Self {
        let (now, before) = (merged as f64, previous as f64);
        if merged == 0 {
            if open > 0 { Self::Stalled } else { Self::Quiet }
        } else if merged.max(previous) < LEAST_MERGES {
            Self::Steady
        } else if now <= before * 0.7 {
            Self::Slowing
        } else if now >= before * 1.3 {
            Self::Faster
        } else {
            Self::Steady
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    merged: usize,
    merged_per_hour: f64,
    opened: usize,
    closed_unmerged: usize,
    median_merge_ms: Option<f64>,
}

impl Flow {
    fn new(prs: &[&TrackedPullRequest], from: Millis, to: Millis) -> Self {
        let within = |time: Option<Millis>| time.is_some_and(|time| is_in(time, from, to));
        let times: Vec<_> = prs.iter().filter(|p| within(p.pr.merged_at)).filter_map(|p| p.pr.merge_time()).collect();
        Self {
            merged: times.len(),
            merged_per_hour: times.len() as f64 / hours(to - from),
            opened: prs.iter().filter(|p| within(Some(p.pr.created_at))).count(),
            closed_unmerged: prs.iter().filter(|p| p.pr.merged_at.is_none() && within(p.pr.closed_at)).count(),
            median_merge_ms: median(times),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Bucket {
    start: Millis,
    merged: usize,
    opened: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    current: Flow,
    previous: Flow,
    open: usize,
    stale: usize,
    last_merged_at: Option<Millis>,
    status: Status,
    buckets: Vec<Bucket>,
}

impl Summary {
    pub fn new(prs: &[&TrackedPullRequest], span: &Span, stale_days: f64) -> Self {
        let current = Flow::new(prs, span.start, span.end);
        let previous = Flow::new(prs, span.previous_start(), span.start);
        let open = prs.iter().filter(|p| p.pr.is_open_at(span.end)).count();
        Self {
            status: Status::new(current.merged, previous.merged, open),
            current,
            previous,
            open,
            stale: prs.iter().filter(|p| p.is_stale_at(span.end, stale_days)).count(),
            last_merged_at: prs.iter().filter_map(|p| p.pr.merged_at).filter(|at| *at <= span.end).max(),
            buckets: buckets(prs, span),
        }
    }
}

fn buckets(prs: &[&TrackedPullRequest], span: &Span) -> Vec<Bucket> {
    let mut buckets: Vec<_> = (0..span.bucket_count())
        .map(|i| Bucket { start: span.start + i as Millis * span.bucket, merged: 0, opened: 0 })
        .collect();
    for pr in prs {
        if let Some(merged) = pr.pr.merged_at.filter(|at| span.holds(*at)) {
            buckets[span.bucket_at(merged)].merged += 1;
        }
        if span.holds(pr.pr.created_at) {
            buckets[span.bucket_at(pr.pr.created_at)].opened += 1;
        }
    }
    buckets
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PacePoint {
    t: f64,
    per_hour: f64,
}

/// Merged pull requests per hour. Each point counts the merges in the trail before it.
pub fn pace_line(prs: &[&TrackedPullRequest], span: &Span) -> Vec<PacePoint> {
    let mut merges: Vec<_> = prs.iter().filter_map(|p| p.pr.merged_at).collect();
    merges.sort_unstable();
    let until = |time: f64| merges.partition_point(|at| *at as f64 <= time);
    span.points(LINE_STEPS)
        .into_iter()
        .map(|t| PacePoint { t, per_hour: (until(t) - until(t - span.trail as f64)) as f64 / hours(span.trail) })
        .collect()
}
