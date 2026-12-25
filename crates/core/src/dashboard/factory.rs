//! The production line: where each open pull request waits, and which station holds the most work.

use std::cmp::Ordering;

use indexmap::IndexMap;
use serde::Serialize;

use crate::{
    Millis,
    pull_request::{PullRequest, Station},
    stats::median,
};

const MAX_PLACES: usize = 8;
const STATIONS: [Station; 8] = [
    Station::Work,
    Station::Ci,
    Station::Review,
    Station::Ready,
    Station::Conflict,
    Station::CiFailed,
    Station::Changes,
    Station::Unknown,
];

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Queue {
    count: usize,
    median_wait_ms: Option<f64>,
}

#[derive(Debug, Serialize)]
struct Place<'a> {
    repo: &'a str,
    station: Station,
    #[serde(flatten)]
    queue: Queue,
}

#[derive(Debug, Serialize)]
pub struct Factory<'a> {
    stations: IndexMap<Station, Queue>,
    bottleneck: Option<Station>,
    places: Vec<Place<'a>>,
}

/// Drafts are work in progress, so they never count as a bottleneck.
fn can_block(station: Station) -> bool {
    !matches!(station, Station::Work | Station::Unknown)
}

impl Queue {
    fn new(waits: Vec<Millis>) -> Self {
        Self { count: waits.len(), median_wait_ms: median(waits) }
    }

    /// The queue with the most work goes first, then the queue with the longest wait.
    fn worst_first(&self, other: &Self) -> Ordering {
        let wait = |queue: &Self| queue.median_wait_ms.unwrap_or_default();
        other.count.cmp(&self.count).then(wait(other).total_cmp(&wait(self)))
    }
}

impl<'a> Factory<'a> {
    pub fn new(open: &[&'a PullRequest], now: Millis) -> Self {
        let mut by_station: IndexMap<Station, Vec<Millis>> = IndexMap::new();
        let mut by_place: IndexMap<(&str, Station), Vec<Millis>> = IndexMap::new();
        for pr in open {
            let (Some(station), Some(since)) = (pr.station, pr.station_since) else { continue };
            by_station.entry(station).or_default().push(now - since);
            if can_block(station) {
                by_place.entry((&pr.repo, station)).or_default().push(now - since);
            }
        }
        let mut found: Vec<_> = by_station.into_iter().map(|(station, waits)| (station, Queue::new(waits))).collect();
        found.sort_by(|(_, a), (_, b)| a.worst_first(b));
        let bottleneck = found.iter().map(|(station, _)| *station).find(|station| can_block(*station));

        let mut stations: IndexMap<_, _> =
            STATIONS.into_iter().map(|station| (station, Queue::new(Vec::new()))).collect();
        stations.extend(found);
        let mut places: Vec<_> = by_place
            .into_iter()
            .map(|((repo, station), waits)| Place { repo, station, queue: Queue::new(waits) })
            .collect();
        places.sort_by(|a, b| a.queue.worst_first(&b.queue));
        places.truncate(MAX_PLACES);
        Self { stations, bottleneck, places }
    }
}
