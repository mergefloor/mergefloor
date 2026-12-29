//! All data of one account, in memory. The host saves it in two tables with few and large rows,
//! because the free plan of Cloudflare counts each row. The host can be a local server or a Worker.

mod docs;
mod entries;
pub mod limits;
mod prs;

pub use docs::Docs;
pub use entries::{Entries, Entry};
pub use prs::{Fetched, Inspection, PrName, Review};

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use self::limits::Limits;
use crate::{
    Millis,
    dashboard::DashboardData,
    error::ReadError,
    quota::{QUOTA_HISTORY, QuotaSample, Quotas},
    repos::{Area, TrackedRepo},
    span::DAY,
};

const REPOS: &str = "repos";
const QUOTAS: &str = "quotas:";

/// The tables that the host must have.
pub const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS docs (key TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT, WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS blocks (
        repo TEXT NOT NULL, block INTEGER NOT NULL, body TEXT NOT NULL, PRIMARY KEY (repo, block)
    ) STRICT, WITHOUT ROWID;";

/// One change that the host must save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    PutDoc {
        key: String,
        body: String,
    },
    DeleteDoc {
        key: String,
    },
    PutBlock {
        repo: String,
        block: u32,
        body: String,
    },
    /// Deletes all blocks of the repo.
    DeleteBlocks {
        repo: String,
    },
}

/// How far the first read of a repo is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// The open pull requests go first: one that closes between the two reads then ends up closed.
    pub open_done: bool,
    pub cursor: Option<String>,
    pub newest: Option<Millis>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repo {
    #[serde(flatten)]
    pub tracked: TrackedRepo,
    /// Something changed at GitHub, and the app did not read it yet.
    #[serde(default)]
    pub is_dirty: bool,
    #[serde(default)]
    pub progress: Progress,
    /// When GitHub refused the last read. The app waits before it tries again.
    #[serde(default)]
    pub failed_at: Option<Millis>,
}

#[derive(Debug, Default)]
pub struct Store {
    /// Small values that belong to the host or to the sync.
    pub docs: Docs,
    repos: BTreeMap<String, Repo>,
    entries: Entries,
    removed: Vec<String>,
}

impl Store {
    /// Makes the store from the saved rows: `(key, body)` of the docs, and the bodies of the blocks.
    ///
    /// # Errors
    ///
    /// When a block is not readable.
    pub fn load(
        docs: impl IntoIterator<Item = (String, String)>,
        blocks: impl IntoIterator<Item = String>,
    ) -> serde_json::Result<Self> {
        let docs = Docs::new(docs);
        let repos: Vec<Repo> = docs.get(REPOS).unwrap_or_default();
        let entries = Entries::load(blocks)?;
        let repos = repos.into_iter().map(|repo| (repo.tracked.name.clone(), repo)).collect();
        Ok(Self { docs, repos, entries, removed: Vec::new() })
    }

    /// Makes a store from the data of another database. All of it is in the next writes.
    #[must_use]
    pub fn import(repos: Vec<Repo>, entries: Vec<Entry>) -> Self {
        let repos = repos.into_iter().map(|repo| (repo.tracked.name.clone(), repo)).collect();
        Self { repos, entries: Entries::import(entries), ..Self::default() }
    }

    /// Gives all changes since the last call. The host must save them in one transaction.
    pub fn take_writes(&mut self) -> Vec<Write> {
        // A store that never had a repo has nothing to save.
        if !self.repos.is_empty() || self.docs.has(REPOS) {
            self.docs.set(REPOS, &self.repos.values().collect::<Vec<_>>());
        }
        let removed = std::mem::take(&mut self.removed).into_iter().map(|repo| Write::DeleteBlocks { repo });
        removed.chain(self.entries.take_writes()).chain(self.docs.take_writes()).collect()
    }

    pub fn repos(&self) -> impl Iterator<Item = &Repo> {
        self.repos.values()
    }

    #[must_use]
    pub fn repo(&self, name: &str) -> Option<&Repo> {
        self.repos.get(name)
    }

    /// Changes a repo. Does nothing when the repo was removed.
    pub fn change_repo(&mut self, name: &str, change: impl FnOnce(&mut Repo)) {
        if let Some(repo) = self.repos.get_mut(name) {
            change(repo);
        }
    }

    /// Makes the list of repos equal to `found`, and deletes the data of all others.
    pub fn set_repos(&mut self, found: impl IntoIterator<Item = (String, Vec<String>)>) {
        let mut old = std::mem::take(&mut self.repos);
        for (name, topics) in found {
            let mut repo = old.remove(&name).unwrap_or_default();
            repo.tracked.name.clone_from(&name);
            repo.tracked.topics = topics;
            self.repos.insert(name, repo);
        }
        for name in old.into_keys() {
            self.entries.remove_repo(&name);
            self.removed.push(name);
        }
    }

    /// Saves pull requests of a repo. Does nothing when the repo was removed during the read.
    pub fn save_prs(&mut self, repo: &str, prs: Vec<Fetched>, now: Millis) {
        if let Some(known) = self.repos.get_mut(repo) {
            known.tracked.synced_at = Some(now);
            known.tracked.error = None;
            self.entries.save(repo, prs, now);
        }
    }

    /// The pull requests, for reads and changes of one part of their data.
    #[must_use]
    pub fn entries(&self) -> &Entries {
        &self.entries
    }

    pub fn entries_mut(&mut self) -> &mut Entries {
        &mut self.entries
    }

    pub fn save_quotas(&mut self, at: Millis, quotas: Quotas) {
        let day = at / DAY;
        let mut samples = self.samples_of(day);
        samples.push(QuotaSample { at, quotas });
        self.docs.set(&format!("{QUOTAS}{day}"), &samples);
        let oldest = (at - QUOTA_HISTORY) / DAY;
        for old in self.quota_days().filter(|day| *day < oldest).collect::<Vec<_>>() {
            self.docs.remove(&format!("{QUOTAS}{old}"));
        }
    }

    fn quota_days(&self) -> impl Iterator<Item = Millis> {
        self.docs.keys(QUOTAS).filter_map(|day| day.parse().ok())
    }

    fn samples_of(&self, day: Millis) -> Vec<QuotaSample> {
        self.docs.get(&format!("{QUOTAS}{day}")).unwrap_or_default()
    }

    /// The samples after `from`, until `to`, in the order of time.
    #[must_use]
    pub fn quota_samples(&self, from: Millis, to: Millis) -> Vec<QuotaSample> {
        let mut days: Vec<_> = self.quota_days().filter(|day| (day + 1) * DAY > from).collect();
        days.sort_unstable();
        days.into_iter().flat_map(|day| self.samples_of(day)).filter(|s| s.at > from && s.at <= to).collect()
    }

    /// The data for a page, from the repos that `can_see` allows.
    /// It has the pull requests that were open after `since`, and all issue links.
    pub fn read(&self, since: Millis, can_see: impl Fn(&str) -> bool) -> DashboardData<'_> {
        let repos: Vec<_> = self.repos.values().map(|r| &r.tracked).filter(|r| can_see(&r.name)).collect();
        let mut data = DashboardData::default();
        for entry in repos.iter().flat_map(|repo| self.entries.of_repo(&repo.name)) {
            data.issue_links.extend(&entry.issues);
            if entry.tracked.pr.closed_at.is_none_or(|closed| closed > since) {
                data.prs.push(&entry.tracked);
            }
        }
        DashboardData { repos, ..data }
    }

    /// The areas that a person made. `owner` is empty on a server for one person.
    /// Empty when they are not readable: [`Self::try_areas`] gives the cause.
    #[must_use]
    pub fn areas(&self, owner: &str) -> Vec<Area> {
        self.try_areas(owner).unwrap_or_default()
    }

    /// The same areas, for a host that reports the cause.
    ///
    /// # Errors
    ///
    /// When the saved areas are not readable.
    pub fn try_areas(&self, owner: &str) -> Result<Vec<Area>, ReadError> {
        self.saved(&format!("areas:{owner}"))
    }

    pub fn set_areas(&mut self, owner: &str, areas: &[Area]) {
        self.docs.set(&format!("areas:{owner}"), &areas);
    }

    /// The highest values that a person accepts. `owner` is the same as for the areas.
    ///
    /// # Errors
    ///
    /// When the saved limits are not readable, so the host can report the cause.
    pub fn limits(&self, owner: &str) -> Result<Limits, ReadError> {
        self.saved(&format!("limits:{owner}"))
    }

    /// A value that a person saved. A missing one is the default.
    fn saved<T: DeserializeOwned + Default>(&self, key: &str) -> Result<T, ReadError> {
        if !self.docs.has(key) {
            return Ok(T::default());
        }
        let body: Value = self.docs.get(key).ok_or(ReadError::NoJson)?;
        Ok(serde_json::from_value(body)?)
    }

    pub fn set_limits(&mut self, owner: &str, limits: &Limits) {
        self.docs.set(&format!("limits:{owner}"), limits);
    }
}
