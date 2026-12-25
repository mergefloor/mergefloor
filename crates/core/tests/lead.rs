mod common;

use common::{answer_for, merged_pr, repo};
use mergefloor_core::{
    dashboard::DashboardData,
    pull_request::{IssueLink, TrackedPullRequest},
    span::HOUR,
};
use serde_json::json;

fn link(issue: u32, pr: &TrackedPullRequest, hours: i64) -> IssueLink {
    let merged_at = pr.pr.merged_at.unwrap();
    IssueLink {
        url: format!("i/{issue}"),
        number: issue,
        title: "i".into(),
        created_at: merged_at - hours * HOUR,
        repo: pr.pr.repo.clone(),
        pr: pr.pr.number,
        merged_at,
    }
}

#[test]
fn an_issue_counts_once_at_the_first_merge_that_closes_it() {
    let prs =
        [merged_pr("a/b", 1, 5, 1), merged_pr("a/b", 2, 1, 1), merged_pr("a/b", 3, 2, 1), merged_pr("x/y", 4, 30, 1)];
    let (first, second, other) = (&prs[0], &prs[1], &prs[3]);
    // The second PR closes the issue 10 again, 4 hours later. The issue 12 is newer than its merge.
    let issue_links =
        [link(10, second, 12), link(10, first, 8), link(11, second, 2), link(12, second, -1), link(13, other, 5)];
    let repos = ["a/b", "x/y"].map(|name| repo(name, &[]));
    let data = DashboardData {
        repos: repos.iter().collect(),
        prs: prs.iter().collect(),
        issue_links: issue_links.iter().collect(),
        ..DashboardData::default()
    };
    let lead = &answer_for("24h", "a/b", &data)["lead"];
    assert_eq!((&lead["issues"], &lead["linkedPrs"], &lead["mergedPrs"]), (&json!(2), &json!(2), &json!(3)));
    assert_eq!(lead["current"], json!({ "p50": 2 * HOUR, "p95": 8 * HOUR, "p99": 8 * HOUR }));
    assert_eq!(lead["previous"]["p50"], json!(null));
    assert_eq!((&lead["slowest"][0]["number"], &lead["slowest"][1]["number"]), (&json!(10), &json!(11)));
    assert_eq!(answer_for("24h", "", &data)["lead"]["previous"]["p50"], 5 * HOUR);
}
