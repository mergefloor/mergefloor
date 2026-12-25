mod common;

use common::{NOW, answer, merged_pr, open_pr};
use mergefloor_core::{
    pull_request::TrackedPullRequest,
    span::{DAY, HOUR},
};
use serde_json::{Value, json};

#[test]
fn counts_merges_per_hour_and_compares_with_the_window_before() {
    let prs = [1, 2, 23, 25, 49].map(|hours_ago| merged_pr("a/b", 1, hours_ago, 3));
    let total = &answer("24h", &prs)["total"];
    assert_eq!(total["current"]["merged"], 3);
    assert_eq!(total["current"]["mergedPerHour"], 3.0 / 24.0);
    assert_eq!(total["previous"]["merged"], 1);
    assert_eq!(total["current"]["medianMergeMs"], (3 * HOUR) as f64);
    assert_eq!(total["lastMergedAt"], NOW - HOUR);
    let buckets = total["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 24);
    assert_eq!(buckets.iter().filter_map(|b| b["merged"].as_i64()).sum::<i64>(), 3);
}

#[test]
fn a_merge_on_an_edge_is_in_exactly_one_window_and_one_bucket() {
    let total = &answer("24h", &[merged_pr("a/b", 1, 0, 0), merged_pr("a/b", 2, 24, 0)])["total"];
    assert_eq!((&total["current"]["merged"], &total["previous"]["merged"]), (&json!(1), &json!(1)));
    assert_eq!(total["buckets"][23]["merged"], 1);
}

#[test]
fn the_status_compares_the_pace_with_the_window_before() {
    let status = |now: usize, before: usize, open: bool| {
        let mut prs: Vec<_> = (0..now).map(|_| merged_pr("a/b", 1, 1, 1)).collect();
        prs.extend((0..before).map(|_| merged_pr("a/b", 1, 30, 1)));
        prs.extend(open.then(|| open_pr("a/b", 2, 1)));
        answer("24h", &prs)["total"]["status"].clone()
    };
    assert_eq!(status(0, 9, true), "stalled");
    assert_eq!(status(0, 9, false), "quiet");
    assert_eq!(status(1, 2, false), "steady");
    assert_eq!(status(5, 10, false), "slowing");
    assert_eq!(status(13, 10, false), "faster");
    assert_eq!(status(10, 10, false), "steady");
}

#[test]
fn the_pace_line_ends_at_the_current_pace_and_the_tape_is_newest_first() {
    let prs =
        vec![merged_pr("a/b", 1, 1, 1), merged_pr("a/b", 2, 2, 1), merged_pr("a/b", 3, 10, 1), open_pr("a/b", 4, 0)];
    let answer = answer("24h", &prs);
    assert_eq!((&answer["line"][0]["perHour"], &answer["line"][96]["perHour"]), (&json!(0.0), &json!(2.0 / 3.0)));
    let tape: Vec<_> = answer["tape"].as_array().unwrap().iter().map(|e| (&e["type"], &e["number"])).take(3).collect();
    assert_eq!(tape, [(&json!("opened"), &json!(4)), (&json!("merged"), &json!(1)), (&json!("opened"), &json!(1))]);
}

#[test]
fn a_past_time_shows_if_a_pr_was_stale_then() {
    let mut pr = merged_pr("a/b", 1, 24, 19 * 24);
    pr.activity = vec![NOW - 12 * DAY];
    let is_stale = |days_ago| pr.is_stale_at(NOW - days_ago * DAY, 3.0);
    assert_eq!([10, 9, 0].map(is_stale), [false, true, false]);
}

/// The value of a trend, some hours before the end of a graph of 24 hours.
fn trend(answer: &Value, name: &str, hours_ago: usize) -> i64 {
    answer["trends"][name][24 - hours_ago].as_i64().unwrap()
}

#[test]
fn the_stale_graph_follows_activity_and_ends_at_the_stale_count() {
    let active = |number, activity: &[i64], updated: i64| TrackedPullRequest {
        activity: activity.iter().map(|hours| NOW - hours * HOUR).collect(),
        pr: mergefloor_core::pull_request::PullRequest {
            updated_at: NOW - updated * HOUR,
            ..open_pr("a/b", number, 20 * 24).pr
        },
    };
    let mut closed = active(4, &[], 6);
    closed.pr.closed_at = Some(NOW - 6 * HOUR);
    // 1: stale during the full period. 2: until its update. 3: from 12 hours ago. 4: until it closed.
    let answer = answer("24h", &[active(1, &[], 480), active(2, &[240], 1), active(3, &[120], 84), closed]);
    let stale = [24, 12, 6, 1, 0].map(|hours| trend(&answer, "stale", hours));
    assert_eq!(stale, [3, 4, 3, 2, 2]);
    assert_eq!(answer["total"]["stale"], 2);
    assert_eq!([24, 0].map(|hours| trend(&answer, "open", hours)), [4, 3]);
    assert_eq!(answer["total"]["current"]["closedUnmerged"], 1);
}
