//! Small statistics on lengths of time.

use crate::Millis;

/// The middle value, or the mean of the two middle values.
#[must_use]
pub fn median(mut values: Vec<Millis>) -> Option<f64> {
    values.sort_unstable();
    let middle = values.len() / 2;
    let high = *values.get(middle)? as f64;
    Some(if values.len() % 2 == 1 { high } else { f64::midpoint(values[middle - 1] as f64, high) })
}

/// The nearest-rank percentile: the smallest value that `percent` of the values do not exceed.
/// The values must be in order.
#[must_use]
pub fn percentile(sorted: &[Millis], percent: usize) -> Option<Millis> {
    let rank = (percent * sorted.len()).div_ceil(100);
    sorted.get(rank.saturating_sub(1)).copied()
}
