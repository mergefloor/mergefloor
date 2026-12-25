//! GitHub counts GraphQL and REST separately. This module decides which one to use, and prepares the quota graph.

use serde::{Deserialize, Serialize};

use crate::{
    Millis,
    span::{DAY, HOUR, MINUTE, Span},
};

/// Other tools share the quotas. When fewer points remain, the app uses the other way, or waits.
pub const RESERVED: u32 = 1000;
pub const QUOTA_HISTORY: Millis = 31 * DAY;
/// The forecast looks at the samples of this time.
pub const LOOK_BACK: Millis = HOUR / 4;
const SHORTEST_FORECAST: Millis = HOUR / 20;
/// Two reset times that are closer than this belong to the same counter. GitHub can change them by a second.
const SAME_RESET: Millis = MINUTE;
const MOST_POINTS: Millis = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Way {
    #[serde(rename = "graphql")]
    GraphQl,
    Rest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quota {
    pub limit: u32,
    pub remaining: u32,
    pub reset_at: Millis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quotas {
    pub graphql: Quota,
    pub rest: Quota,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaSample {
    pub at: Millis,
    #[serde(flatten)]
    pub quotas: Quotas,
}

impl Quota {
    fn is_usable(&self, now: Millis) -> bool {
        self.reset_at <= now || self.remaining >= RESERVED
    }

    fn used_percent(&self) -> f64 {
        100.0 * (1.0 - f64::from(self.remaining) / f64::from(self.limit))
    }
}

impl Quotas {
    #[must_use]
    pub fn of(&self, way: Way) -> &Quota {
        match way {
            Way::GraphQl => &self.graphql,
            Way::Rest => &self.rest,
        }
    }
}

/// `GraphQL` goes first, because one point reads 100 repos. None means that both quotas are low.
#[must_use]
pub fn choose_way(quotas: Option<&Quotas>, now: Millis) -> Option<Way> {
    let Some(quotas) = quotas else { return Some(Way::GraphQl) };
    [Way::GraphQl, Way::Rest].into_iter().find(|way| quotas.of(*way).is_usable(now))
}

/// Tells when a quota ends at the current speed. None when it lasts until the reset.
#[must_use]
pub fn runs_out_at(samples: &[QuotaSample], way: Way, now: Millis) -> Option<f64> {
    let last = samples.last()?;
    let quota = last.quotas.of(way);
    if quota.reset_at <= now {
        return None;
    }
    let first = samples
        .iter()
        .find(|s| s.at >= now - LOOK_BACK && (s.quotas.of(way).reset_at - quota.reset_at).abs() < SAME_RESET)?;
    let time = last.at - first.at;
    let used = f64::from(first.quotas.of(way).remaining) - f64::from(quota.remaining);
    if time < SHORTEST_FORECAST || used <= 0.0 {
        return None;
    }
    let end = last.at as f64 + (f64::from(quota.remaining) * time as f64) / used;
    (end < quota.reset_at as f64).then_some(end)
}

/// Follows all counters of one quota. GitHub can keep more than one counter for an account, and each request
/// goes to one of them. The quota request shows only one, so the answers of real requests count too.
#[derive(Debug, Default)]
pub struct Counters(Vec<Quota>);

impl Counters {
    pub fn see(&mut self, quota: Quota) {
        self.0.retain(|c| (c.reset_at - quota.reset_at).abs() >= SAME_RESET);
        self.0.push(quota);
    }

    /// The counter with the fewest points, because the next request can go to it.
    pub fn lowest(&mut self, now: Millis) -> Option<Quota> {
        if self.0.iter().any(|c| c.reset_at > now) {
            self.0.retain(|c| c.reset_at > now);
        }
        self.0.iter().min_by_key(|c| c.remaining).copied()
    }
}

/// The highest use of each quota in one step of the graph, in percent. None means that the app has no sample there.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuotaPoint {
    pub at: f64,
    pub graphql: Option<f64>,
    pub rest: Option<f64>,
}

#[must_use]
pub fn quota_graph(samples: &[QuotaSample], span: &Span) -> Vec<QuotaPoint> {
    let length = span.length();
    // The app takes one sample each minute, so a step needs 2 minutes or more.
    let steps = MOST_POINTS.min(length / (2 * MINUTE));
    if steps < 1 {
        return Vec::new();
    }
    let mut points: Vec<_> = (1..=steps)
        .map(|i| QuotaPoint { at: span.start as f64 + (i * length) as f64 / steps as f64, graphql: None, rest: None })
        .collect();
    for sample in samples.iter().filter(|s| span.holds(s.at)) {
        let step = (((sample.at - span.start) * steps) / length).min(steps - 1);
        let point = &mut points[step as usize];
        let highest = |old: Option<f64>, quota: &Quota| Some(old.unwrap_or(0.0).max(quota.used_percent()));
        point.graphql = highest(point.graphql, &sample.quotas.graphql);
        point.rest = highest(point.rest, &sample.quotas.rest);
    }
    points
}
