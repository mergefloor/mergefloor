//! Counts what the app uses of the two quotas of GitHub.

use mergefloor_core::{
    Millis,
    quota::{Counters, Quota, Quotas, Way, choose_way},
    span::{HOUR, MINUTE},
};
use reqwest::{StatusCode, header::HeaderMap};
use serde::Serialize;

use crate::Error;

const DEFAULT_LIMIT: u32 = 5000;

/// Points that the app used, for each quota.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Spent {
    pub graphql: u32,
    pub rest: u32,
}

#[derive(Debug, Default)]
pub struct Usage {
    graphql: Counters,
    rest: Counters,
    /// The points that count against the hourly budget.
    pub total: u32,
    recent: Vec<(Millis, Way, u32)>,
}

pub fn number(headers: &HeaderMap, name: &str) -> Option<Millis> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

impl Usage {
    fn counters(&mut self, way: Way) -> &mut Counters {
        match way {
            Way::GraphQl => &mut self.graphql,
            Way::Rest => &mut self.rest,
        }
    }

    pub fn see(&mut self, way: Way, quota: Quota) {
        self.counters(way).see(quota);
    }

    /// Notes the points that remain. The answer of a normal request does not tell the limit.
    pub fn see_remaining(&mut self, way: Way, remaining: u32, reset_at: Millis, now: Millis) {
        let limit = self.counters(way).lowest(now).map_or(DEFAULT_LIMIT, |quota| quota.limit);
        self.see(way, Quota { limit, remaining, reset_at });
    }

    pub fn quotas(&mut self, now: Millis) -> Option<Quotas> {
        Some(Quotas { graphql: self.graphql.lowest(now)?, rest: self.rest.lowest(now)? })
    }

    pub fn way(&mut self, now: Millis) -> Option<Way> {
        choose_way(self.quotas(now).as_ref(), now)
    }

    pub fn spend(&mut self, way: Way, cost: u32, now: Millis) {
        self.recent.push((now, way, cost));
    }

    pub fn spent_last_hour(&mut self, now: Millis) -> Spent {
        self.recent.retain(|(at, ..)| *at > now - HOUR);
        let sum = |wanted| self.recent.iter().filter(|(_, way, _)| *way == wanted).map(|(.., cost)| cost).sum();
        Spent { graphql: sum(Way::GraphQl), rest: sum(Way::Rest) }
    }

    /// Makes the error for a refused request. `is_limit` tells that GitHub named a rate limit in the answer.
    pub fn refused(
        &mut self,
        way: Way,
        (status, headers): (StatusCode, &HeaderMap),
        message: String,
        is_limit: bool,
        now: Millis,
    ) -> Error {
        let is_empty = number(headers, "x-ratelimit-remaining") == Some(0);
        let is_forbidden = status == StatusCode::FORBIDDEN
            && (is_empty || headers.contains_key("retry-after") || message.to_lowercase().contains("rate limit"));
        if !(is_limit || is_forbidden || status == StatusCode::TOO_MANY_REQUESTS) {
            return if status.is_success() {
                Error::Query(message)
            } else {
                Error::Refused { status: status.as_u16(), message }
            };
        }
        let known = self.quotas(now);
        let reset = if is_empty {
            number(headers, "x-ratelimit-reset").map(|seconds| seconds * 1000)
        } else {
            known.filter(|_| is_limit).map(|quotas| quotas.of(way).reset_at)
        };
        let until = match number(headers, "retry-after") {
            Some(seconds) if seconds > 0 => now + seconds * 1000,
            // GitHub asks for a wait of at least one minute when it gives no time.
            _ => reset.filter(|at| *at > now).unwrap_or(now + MINUTE),
        };
        let is_one_quota = is_empty || is_limit;
        if is_one_quota {
            self.see_remaining(way, 0, until, now);
        }
        Error::RateLimited { until, is_one_quota: is_one_quota && known.is_some() }
    }
}
