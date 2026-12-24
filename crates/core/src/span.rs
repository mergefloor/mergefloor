//! The period that the page shows: a preset, the last N, or an exact start and end.

use serde::Serialize;

use crate::{Millis, error::SpanError};

pub const MINUTE: Millis = 60_000;
pub const HOUR: Millis = 60 * MINUTE;
pub const DAY: Millis = 24 * HOUR;

/// The app keeps this much history. A span plus the span before it must fit in it.
pub const HISTORY: Millis = 2 * 366 * DAY;
const OLDEST_START: Millis = HISTORY / 2;
const SHORTEST: Millis = 5 * MINUTE;
const MOST_BUCKETS: f64 = 60.0;
/// The trail is this part of the span.
const TRAIL_PART: f64 = 8.0;

/// The steps that a chart can have. People can read all of them.
const STEPS: [(Millis, &str); 13] = [
    (MINUTE, "minute"),
    (5 * MINUTE, "5 minutes"),
    (15 * MINUTE, "15 minutes"),
    (30 * MINUTE, "30 minutes"),
    (HOUR, "hour"),
    (3 * HOUR, "3 hours"),
    (6 * HOUR, "6 hours"),
    (12 * HOUR, "12 hours"),
    (DAY, "day"),
    (3 * DAY, "3 days"),
    (7 * DAY, "7 days"),
    (30 * DAY, "30 days"),
    (91 * DAY, "91 days"),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Span {
    pub start: Millis,
    pub end: Millis,
    /// The length of one step in the bar charts.
    pub bucket: Millis,
    pub bucket_label: &'static str,
    /// The time that one point of a line looks back.
    pub trail: Millis,
    pub trail_label: &'static str,
}

/// The fields of a request that name a span: `window=24h`, `last=<ms>`, or `from=<ms>&to=<ms>`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SpanQuery<'a> {
    pub window: Option<&'a str>,
    pub last: Option<&'a str>,
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
}

fn step_from(length: f64) -> (Millis, &'static str) {
    *STEPS.iter().find(|(step, _)| *step as f64 >= length).unwrap_or(&STEPS[STEPS.len() - 1])
}

/// No real time is farther from 1970 than this. It keeps a sum of times far below the limit of the type.
const FARTHEST: f64 = 1e15;

/// Reads a number like JavaScript does: empty or blank text is 0.
fn parse_millis(text: &str) -> Option<Millis> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0);
    }
    text.parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| n.round().clamp(-FARTHEST, FARTHEST) as Millis)
}

impl Span {
    #[must_use]
    pub fn new(start: Millis, end: Millis) -> Self {
        let length = (end - start) as f64;
        let (bucket, bucket_label) = step_from(length / MOST_BUCKETS);
        let (trail, trail_label) = step_from(length / TRAIL_PART);
        Self { start, end, bucket, bucket_label, trail, trail_label }
    }

    /// A span with a fixed name. None when the name is not known.
    #[must_use]
    pub fn preset(name: &str, now: Millis) -> Option<Self> {
        let (length, bucket) = match name {
            "1h" => (HOUR, MINUTE),
            "24h" => (DAY, HOUR),
            "7d" => (7 * DAY, 6 * HOUR),
            "30d" => (30 * DAY, DAY),
            _ => return None,
        };
        let (bucket, bucket_label) = step_from(bucket as f64);
        Some(Self { bucket, bucket_label, ..Self::new(now - length, now) })
    }

    /// Reads a span from a request.
    ///
    /// # Errors
    ///
    /// A [`SpanError`] with a text for the person when the span is not valid.
    pub fn read(query: SpanQuery, now: Millis) -> Result<Self, SpanError> {
        let (start, end) = match (query.last, query.from) {
            (None, None) => {
                let name = query.window.unwrap_or("7d");
                return Self::preset(name, now).ok_or_else(|| SpanError::UnknownWindow(name.to_string()));
            }
            (Some(last), _) => (now - parse_millis(last).ok_or(SpanError::NotValid)?, now),
            (None, Some(from)) => {
                let end = match query.to.filter(|to| !to.is_empty()) {
                    Some(to) => parse_millis(to).ok_or(SpanError::NotValid)?.min(now),
                    None => now,
                };
                (parse_millis(from).ok_or(SpanError::NotValid)?, end)
            }
        };
        if end - start < SHORTEST {
            return Err(SpanError::TooShort);
        }
        if start < now - OLDEST_START {
            return Err(SpanError::TooOld);
        }
        Ok(Self::new(start, end))
    }

    #[must_use]
    pub fn length(&self) -> Millis {
        self.end - self.start
    }

    /// The start of the period before this one. Both have the same length.
    #[must_use]
    pub fn previous_start(&self) -> Millis {
        self.start - self.length()
    }

    #[must_use]
    pub fn bucket_count(&self) -> usize {
        (self.length().max(0) as u64).div_ceil(self.bucket as u64) as usize
    }

    /// The bucket of a time that is in the span. A time before the start gives the first bucket.
    #[must_use]
    pub fn bucket_at(&self, time: Millis) -> usize {
        (((time - self.start).max(0) / self.bucket) as usize).min(self.bucket_count().saturating_sub(1))
    }

    #[must_use]
    pub fn holds(&self, time: Millis) -> bool {
        is_in(time, self.start, self.end)
    }

    /// `count + 1` times from the start to the end, with equal steps. With a count of 0 it is the start alone.
    #[must_use]
    pub fn points(&self, count: usize) -> Vec<f64> {
        if count == 0 {
            return vec![self.start as f64];
        }
        (0..=count).map(|i| self.start as f64 + (i as f64 * self.length() as f64) / count as f64).collect()
    }
}

/// A period holds its end, and not its start. So a time is in exactly one of two periods that touch.
#[must_use]
pub fn is_in(time: Millis, from: Millis, to: Millis) -> bool {
    time > from && time <= to
}

/// The hours in a length of time.
#[must_use]
pub fn hours(length: Millis) -> f64 {
    length as f64 / HOUR as f64
}
