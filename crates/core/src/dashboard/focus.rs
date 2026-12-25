//! Focus: which share of the work each area gets.

use std::{cmp::Reverse, collections::HashMap};

use indexmap::IndexMap;
use serde::Serialize;

use crate::{
    Millis,
    pull_request::{PullRequest, TrackedPullRequest},
    repos::{Area, AreaFinder, OTHER, TrackedRepo},
    span::{Span, is_in},
};

const MAX_TOP_REPOS: usize = 3;

#[derive(Debug, Serialize)]
struct TopRepo {
    name: String,
    worked: usize,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    name: String,
    /// None for the repos that are in no area.
    slot: Option<usize>,
    repos: usize,
    /// The pull requests that opened, merged or closed in the span.
    worked: usize,
    merged: usize,
    opened: usize,
    open: usize,
    buckets: Vec<usize>,
    share: f64,
    share_before: Option<f64>,
    top: Vec<TopRepo>,
}

#[derive(Debug, Serialize)]
pub struct Focus {
    total: usize,
    rows: Vec<Row>,
}

/// A row, with the counts that only the calculation needs.
#[derive(Default)]
struct Count<'a> {
    row: Row,
    before: usize,
    per_repo: IndexMap<&'a str, usize>,
}

/// The last time in the period that a pull request opened, merged or closed.
fn worked_at(pr: &PullRequest, from: Millis, to: Millis) -> Option<Millis> {
    [Some(pr.created_at), pr.closed_at].into_iter().flatten().filter(|at| is_in(*at, from, to)).max()
}

impl<'a> Count<'a> {
    fn new(name: &str, slot: Option<usize>, buckets: usize) -> Self {
        Self { row: Row { name: name.into(), slot, buckets: vec![0; buckets], ..Row::default() }, ..Self::default() }
    }

    fn add(&mut self, pr: &'a PullRequest, span: &Span) {
        self.row.open += usize::from(pr.is_open_at(span.end));
        self.row.opened += usize::from(span.holds(pr.created_at));
        self.row.merged += usize::from(pr.merged_at.is_some_and(|at| span.holds(at)));
        self.before += usize::from(worked_at(pr, span.previous_start(), span.start).is_some());
        if let Some(at) = worked_at(pr, span.start, span.end) {
            self.row.worked += 1;
            self.row.buckets[span.bucket_at(at)] += 1;
            *self.per_repo.entry(&pr.repo).or_default() += 1;
        }
    }

    fn finish(self, total: usize, total_before: usize) -> Row {
        let part = |count: usize, all: usize| (all > 0).then(|| count as f64 / all as f64);
        let mut top: Vec<_> =
            self.per_repo.into_iter().map(|(name, worked)| TopRepo { name: name.into(), worked }).collect();
        top.sort_by_key(|repo| Reverse(repo.worked));
        top.truncate(MAX_TOP_REPOS);
        Row {
            share: part(self.row.worked, total).unwrap_or_default(),
            share_before: part(self.before, total_before),
            top,
            ..self.row
        }
    }
}

impl Focus {
    pub fn new(
        prs: &[&TrackedPullRequest],
        repos: &[&TrackedRepo],
        areas: &[Area],
        finder: &AreaFinder,
        span: &Span,
    ) -> Self {
        let mut sorted: Vec<_> = areas.iter().map(|area| (area.name.as_str(), Some(area.slot))).collect();
        sorted.sort_by_key(|(_, slot)| *slot);
        sorted.push((OTHER, None));
        let mut counts: IndexMap<_, _> =
            sorted.into_iter().map(|(name, slot)| (name, Count::new(name, slot, span.bucket_count()))).collect();
        let homes: HashMap<_, _> = repos.iter().map(|r| (r.name.as_str(), finder.area_of(&r.name))).collect();
        for home in homes.values() {
            counts[home].row.repos += 1;
        }
        for pr in prs {
            counts[homes[pr.pr.repo.as_str()]].add(&pr.pr, span);
        }
        let total = counts.values().map(|c| c.row.worked).sum();
        let total_before = counts.values().map(|c| c.before).sum();
        let rows = counts
            .into_values()
            .filter(|c| c.row.slot.is_some() || c.row.repos > 0)
            .map(|c| c.finish(total, total_before))
            .collect();
        Self { total, rows }
    }
}
