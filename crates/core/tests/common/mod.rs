//! Makes small data sets, and gives the answer as the page sees it.

// Each test file uses a different part of this module.
#![allow(dead_code)]

use mergefloor_core::{
    Millis,
    dashboard::{DashboardData, Query, Request, build_dashboard},
    pull_request::{PullRequest, Station, TrackedPullRequest},
    repos::TrackedRepo,
    span::{DAY, HOUR},
};
use serde_json::Value;

pub const NOW: Millis = 1000 * DAY;

/// An open pull request that had its only activity `hours_ago`.
pub fn open_pr(repo: &str, number: u32, hours_ago: i64) -> TrackedPullRequest {
    let created_at = NOW - hours_ago * HOUR;
    let pr = PullRequest {
        repo: repo.into(),
        number,
        title: "t".into(),
        url: "u".into(),
        author: "x".into(),
        is_draft: false,
        review_decision: None,
        created_at,
        updated_at: created_at,
        merged_at: None,
        closed_at: None,
        ci: Some("SUCCESS".into()),
        mergeable: Some("MERGEABLE".into()),
        inspected_at: Some(created_at),
        station: Some(Station::Ready),
        station_since: Some(created_at),
    };
    TrackedPullRequest { pr, activity: Vec::new() }
}

/// A pull request that was open for `hours`, and merged `hours_ago`.
pub fn merged_pr(repo: &str, number: u32, hours_ago: i64, hours: i64) -> TrackedPullRequest {
    let mut pr = open_pr(repo, number, hours_ago + hours);
    let merged = NOW - hours_ago * HOUR;
    (pr.pr.merged_at, pr.pr.closed_at, pr.pr.updated_at) = (Some(merged), Some(merged), merged);
    pr
}

pub fn repo(name: &str, topics: &[&str]) -> TrackedRepo {
    TrackedRepo {
        name: name.into(),
        watermark: None,
        synced_at: None,
        error: None,
        topics: topics.iter().map(|t| (*t).into()).collect(),
    }
}

/// The answer for a preset. The data tracks each repo that has a pull request.
pub fn answer(window: &str, prs: &[TrackedPullRequest]) -> Value {
    let mut names: Vec<_> = prs.iter().map(|p| p.pr.repo.clone()).collect();
    names.sort();
    names.dedup();
    let repos: Vec<_> = names.iter().map(|name| repo(name, &[])).collect();
    let data = DashboardData { repos: repos.iter().collect(), prs: prs.iter().collect(), ..DashboardData::default() };
    answer_for(window, "", &data)
}

pub fn answer_for(window: &str, filter: &str, data: &DashboardData) -> Value {
    let query = Query { window: Some(window.into()), filter: Some(filter.into()), ..Query::default() };
    let request = Request::read(&query, NOW).unwrap();
    serde_json::to_value(build_dashboard(data, &request, NOW)).unwrap()
}
