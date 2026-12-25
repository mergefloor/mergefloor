//! Small graphs for the summary tiles. All graphs have the same points in time.

use serde::Serialize;

use crate::{
    Millis,
    pull_request::TrackedPullRequest,
    span::{DAY, Span, hours},
    stats::median,
};

const STEPS: usize = 24;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Trends {
    at: Vec<f64>,
    per_hour: Vec<f64>,
    merged: Vec<usize>,
    opened: Vec<usize>,
    merge_ms: Vec<Option<f64>>,
    open: Vec<usize>,
    stale: Vec<usize>,
}

/// A period that holds its start and not its end.
type Period = (f64, f64);

impl Trends {
    pub fn new(prs: &[&TrackedPullRequest], span: &Span, stale_days: f64) -> Self {
        let at = span.points(STEPS);
        let is_recent = |time: Millis, t: f64| time as f64 > t - span.trail as f64 && time as f64 <= t;
        let merge_times = |t: f64| -> Vec<Millis> {
            prs.iter()
                .filter(|p| p.pr.merged_at.is_some_and(|m| is_recent(m, t)))
                .filter_map(|p| p.pr.merge_time())
                .collect()
        };
        let merged: Vec<_> = at.iter().map(|t| merge_times(*t)).collect();
        let open: Vec<_> = prs.iter().map(|p| (p.pr.created_at as f64, end_of(p))).collect();
        let stale: Vec<_> = prs.iter().flat_map(|p| stale_periods(p, span, stale_days)).collect();
        Self {
            per_hour: merged.iter().map(|times| times.len() as f64 / hours(span.trail)).collect(),
            merged: merged.iter().map(Vec::len).collect(),
            opened: at.iter().map(|t| prs.iter().filter(|p| is_recent(p.pr.created_at, *t)).count()).collect(),
            merge_ms: merged.into_iter().map(median).collect(),
            open: count_at(&at, &open),
            stale: count_at(&at, &stale),
            at,
        }
    }
}

fn count_at(times: &[f64], periods: &[Period]) -> Vec<usize> {
    times.iter().map(|t| periods.iter().filter(|(from, to)| from <= t && t < to).count()).collect()
}

fn end_of(pr: &TrackedPullRequest) -> f64 {
    pr.pr.closed_at.map_or(f64::INFINITY, |at| at as f64)
}

/// A pull request is stale from `stale_days` after an activity until the next activity, or until it closes.
fn stale_periods(pr: &TrackedPullRequest, span: &Span, stale_days: f64) -> Vec<Period> {
    let (created, end, wait) = (pr.pr.created_at as f64, end_of(pr), stale_days * DAY as f64);
    if end < span.start as f64 || end.min(span.end as f64) - created < wait {
        return Vec::new();
    }
    let mut times: Vec<_> =
        pr.activity.iter().chain([&pr.pr.created_at, &pr.pr.updated_at]).map(|at| *at as f64).collect();
    times.retain(|at| *at >= created && *at < end);
    times.sort_by(f64::total_cmp);
    let next = times.iter().copied().skip(1).chain([end]);
    times.iter().map(|at| at + wait).zip(next).filter(|(from, to)| from < to).collect()
}
