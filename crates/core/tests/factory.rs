mod common;

use common::{NOW, answer, open_pr};
use mergefloor_core::{
    pull_request::{PullRequest, Station},
    span::HOUR,
};
use serde_json::json;

fn station(change: impl FnOnce(&mut PullRequest)) -> Station {
    let mut pr = open_pr("a/b", 1, 1).pr;
    change(&mut pr);
    pr.find_station()
}

#[test]
fn rework_goes_before_waiting() {
    let set = |field: &mut Option<String>, value: &str| *field = Some(value.into());
    assert_eq!(station(|_| {}), Station::Ready);
    assert_eq!(station(|p| p.ci = None), Station::Ready);
    assert_eq!(station(|p| p.inspected_at = None), Station::Unknown);
    let draft = station(|p| {
        p.is_draft = true;
        set(&mut p.mergeable, "CONFLICTING");
    });
    assert_eq!(draft, Station::Work);
    let checks = |ci: &str, review: &str| {
        station(|p| {
            set(&mut p.ci, ci);
            set(&mut p.review_decision, review);
        })
    };
    assert_eq!(checks("FAILURE", "REVIEW_REQUIRED"), Station::CiFailed);
    assert_eq!(checks("PENDING", "CHANGES_REQUESTED"), Station::Changes);
    assert_eq!(checks("PENDING", "REVIEW_REQUIRED"), Station::Ci);
    assert_eq!(checks("SUCCESS", "REVIEW_REQUIRED"), Station::Review);
    let conflict = station(|p| {
        set(&mut p.mergeable, "CONFLICTING");
        set(&mut p.ci, "FAILURE");
    });
    assert_eq!(conflict, Station::Conflict);
}

#[test]
fn the_bottleneck_is_the_longest_queue_that_is_not_a_draft() {
    let wait = |repo: &str, station, hours: i64| {
        let mut pr = open_pr(repo, 1, 100);
        (pr.pr.station, pr.pr.station_since) = (Some(station), Some(NOW - hours * HOUR));
        pr
    };
    let factory = &answer(
        "24h",
        &[
            wait("a/x", Station::Work, 9),
            wait("a/x", Station::Work, 9),
            wait("a/x", Station::Work, 9),
            wait("a/x", Station::Review, 9),
            wait("a/x", Station::Ready, 4),
            wait("a/y", Station::Ready, 2),
        ],
    )["factory"];
    assert_eq!(factory["bottleneck"], "ready");
    assert_eq!(factory["stations"]["ready"], json!({ "count": 2, "medianWaitMs": (3 * HOUR) as f64 }));
    assert_eq!(factory["stations"]["conflict"], json!({ "count": 0, "medianWaitMs": null }));
    let places: Vec<_> = factory["places"].as_array().unwrap().iter().map(|p| (&p["repo"], &p["station"])).collect();
    let expected = [("a/x", "review"), ("a/x", "ready"), ("a/y", "ready")].map(|(r, s)| (json!(r), json!(s)));
    assert_eq!(places, expected.each_ref().map(|(r, s)| (r, s)));
    assert_eq!(answer("24h", &[])["factory"]["bottleneck"], json!(null));
}
