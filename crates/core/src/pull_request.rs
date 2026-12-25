//! A pull request, and everything that the app knows about it.

use serde::{Deserialize, Serialize};

use crate::{Millis, span::DAY};

/// The place on the production line where an open pull request waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Station {
    Work,
    Ci,
    Review,
    Ready,
    Conflict,
    CiFailed,
    Changes,
    /// The app did not inspect the pull request yet.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    pub repo: String,
    pub number: u32,
    pub title: String,
    pub url: String,
    pub author: String,
    pub is_draft: bool,
    pub review_decision: Option<String>,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub merged_at: Option<Millis>,
    pub closed_at: Option<Millis>,
    /// The state of all checks on the last commit. None when there are no checks.
    pub ci: Option<String>,
    pub mergeable: Option<String>,
    /// None until the first inspection. Then `ci` and `mergeable` have no meaning yet.
    pub inspected_at: Option<Millis>,
    /// None when the pull request was closed before the app saw it.
    pub station: Option<Station>,
    pub station_since: Option<Millis>,
}

/// An issue, and the merged pull request that closes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueLink {
    pub url: String,
    pub number: u32,
    pub title: String,
    pub created_at: Millis,
    /// The repo of the pull request.
    pub repo: String,
    /// The number of the pull request.
    pub pr: u32,
    pub merged_at: Millis,
}

/// A pull request with the times when it had activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedPullRequest {
    #[serde(flatten)]
    pub pr: PullRequest,
    #[serde(default)]
    pub activity: Vec<Millis>,
}

impl PullRequest {
    /// Finds the one thing that the pull request waits for. Rework goes first, because nothing else helps until it is done.
    #[must_use]
    pub fn find_station(&self) -> Station {
        let (ci, review) = (self.ci.as_deref(), self.review_decision.as_deref());
        if self.is_draft {
            Station::Work
        } else if self.inspected_at.is_none() {
            Station::Unknown
        } else if self.mergeable.as_deref() == Some("CONFLICTING") {
            Station::Conflict
        } else if matches!(ci, Some("FAILURE" | "ERROR")) {
            Station::CiFailed
        } else if review == Some("CHANGES_REQUESTED") {
            Station::Changes
        } else if matches!(ci, Some("PENDING" | "EXPECTED")) {
            Station::Ci
        } else if review == Some("REVIEW_REQUIRED") {
            Station::Review
        } else {
            Station::Ready
        }
    }

    #[must_use]
    pub fn is_open_at(&self, time: Millis) -> bool {
        self.created_at <= time && self.closed_at.is_none_or(|closed| closed > time)
    }

    /// The time from the start of the pull request to its merge.
    #[must_use]
    pub fn merge_time(&self) -> Option<Millis> {
        self.merged_at.map(|merged| merged - self.created_at)
    }
}

impl TrackedPullRequest {
    /// Tells if the pull request was open at `time`, with no activity for `stale_days` before it.
    #[must_use]
    pub fn is_stale_at(&self, time: Millis, stale_days: f64) -> bool {
        if !self.pr.is_open_at(time) {
            return false;
        }
        let last = if self.pr.updated_at <= time {
            self.pr.updated_at
        } else {
            self.activity.iter().copied().filter(|at| *at <= time).fold(self.pr.created_at, Millis::max)
        };
        (time - last) as f64 >= stale_days * DAY as f64
    }
}
