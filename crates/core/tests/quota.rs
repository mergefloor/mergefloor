use mergefloor_core::{
    Millis,
    quota::{Counters, Quota, QuotaSample, Quotas, Way, choose_way, quota_graph, runs_out_at},
    span::{HOUR, MINUTE, Span},
};

const NOW: Millis = 1000 * HOUR;

fn quota(remaining: u32, reset_at: Millis) -> Quota {
    Quota { limit: 5000, remaining, reset_at }
}

fn sample(seconds_ago: Millis, graphql: u32, rest: u32) -> QuotaSample {
    let quotas = Quotas { graphql: quota(graphql, NOW + HOUR / 2), rest: quota(rest, NOW + HOUR / 4) };
    QuotaSample { at: NOW - seconds_ago * 1000, quotas }
}

#[test]
fn the_app_uses_graphql_then_rest_then_waits_and_returns_after_a_reset() {
    let choose = |graphql, rest, now| choose_way(Some(&sample(0, graphql, rest).quotas), now);
    assert_eq!(choose_way(None, NOW), Some(Way::GraphQl));
    assert_eq!(choose(1000, 0, NOW), Some(Way::GraphQl));
    assert_eq!(choose(999, 4000, NOW), Some(Way::Rest));
    assert_eq!(choose(999, 999, NOW), None);
    assert_eq!(choose(0, 0, NOW + HOUR / 4), Some(Way::Rest));
    assert_eq!(choose(0, 0, NOW + HOUR / 2), Some(Way::GraphQl));
}

#[test]
fn the_lowest_of_two_counters_counts_until_it_resets() {
    let mut counters = Counters::default();
    for (remaining, minutes) in [(3557, 25), (855, 7), (3556, 25)] {
        counters.see(quota(remaining, NOW + minutes * MINUTE));
    }
    assert_eq!(counters.lowest(NOW).unwrap().remaining, 855);
    counters.see(quota(851, NOW + 7 * MINUTE + 1000));
    assert_eq!(counters.lowest(NOW).unwrap().remaining, 851);
    assert_eq!(counters.lowest(NOW + 8 * MINUTE).unwrap().remaining, 3556);
    assert_eq!(counters.lowest(NOW + 30 * MINUTE).unwrap().reset_at, NOW + 25 * MINUTE);
}

#[test]
fn the_forecast_warns_only_when_a_quota_ends_before_its_reset() {
    let samples = [sample(600, 4000, 2000), sample(0, 3900, 1000)];
    assert_eq!(runs_out_at(&samples, Way::Rest, NOW), Some((NOW + 10 * MINUTE) as f64));
    assert_eq!(runs_out_at(&samples, Way::GraphQl, NOW), None);
    assert_eq!(runs_out_at(&samples[1..], Way::Rest, NOW), None);
    assert_eq!(runs_out_at(&[], Way::Rest, NOW), None);
}

#[test]
fn the_graph_shows_the_highest_use_in_each_step_and_no_value_without_a_sample() {
    let span = Span::preset("1h", NOW).unwrap();
    let points = quota_graph(&[sample(60, 5000, 0), sample(30, 2500, 5000)], &span);
    assert_eq!(points.len(), 30);
    assert_eq!((points[29].graphql, points[29].rest), (Some(50.0), Some(100.0)));
    assert_eq!(points[0].rest, None);
}

#[test]
fn a_span_shorter_than_one_step_has_no_graph() {
    assert_eq!(quota_graph(&[sample(0, 1, 1)], &Span::new(NOW - MINUTE, NOW)).len(), 0);
    assert_eq!(quota_graph(&[], &Span::new(5, 5)).len(), 0);
}
