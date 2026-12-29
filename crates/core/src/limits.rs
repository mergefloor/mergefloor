//! The highest values that a person accepts. The page raises an alarm for a value over its limit.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::error::LimitError;

/// The highest accepted value for each path of the answer.
pub type Limits = BTreeMap<String, f64>;

/// The paths that can have a limit. Each one is a value where more is worse.
const PATHS: [&str; 7] = [
    "total.open",
    "total.stale",
    "total.current.opened",
    "total.current.medianMergeMs",
    "lead.current.p50",
    "lead.current.p95",
    "lead.current.p99",
];
const STATIONS: [&str; 7] = ["work", "ci", "review", "ready", "conflict", "ciFailed", "changes"];

fn can_have_limit(path: &str) -> bool {
    let station = path.strip_prefix("factory.stations.").and_then(|rest| rest.split_once('.'));
    PATHS.contains(&path)
        || station.is_some_and(|(name, value)| STATIONS.contains(&name) && matches!(value, "count" | "medianWaitMs"))
}

/// Reads the limits that a person sends.
///
/// # Errors
///
/// A [`LimitError`] with a text for the person when a limit is not valid.
pub fn read_limits(input: &Value) -> Result<Limits, LimitError> {
    let limits = input.as_object().ok_or(LimitError::NoMap)?;
    let read = |(path, max): (&String, &Value)| {
        if !can_have_limit(path) {
            return Err(LimitError::UnknownPath(path.clone()));
        }
        let max = max.as_f64().filter(|max| *max >= 0.0).ok_or_else(|| LimitError::NoNumber(path.clone()))?;
        Ok((path.clone(), max))
    };
    limits.iter().map(read).collect()
}
