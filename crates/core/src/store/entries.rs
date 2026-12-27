//! The pull requests of all repos. They go to the database in blocks.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

use serde::{Deserialize, Serialize};

use super::{Fetched, Inspection, PrName, Review, Write};
use crate::{
    Millis,
    pull_request::{IssueLink, PullRequest, Station, TrackedPullRequest},
};

/// A block has at most this many pull requests, so it stays far below the limit of 2 MB for a row.
const BLOCK_SIZE: u32 = 256;
/// A pull request that changes very often keeps its newest activity only, so its block stays small.
const MOST_ACTIVITY: usize = 300;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    #[serde(flatten)]
    pub tracked: TrackedPullRequest,
    #[serde(default)]
    pub issues: Vec<IssueLink>,
    /// When the app read the issues. None when it did not.
    pub issues_at: Option<Millis>,
    /// When the app read the timeline. None when it did not.
    pub timeline_at: Option<Millis>,
}

impl Entry {
    fn new(repo: &str, new: Fetched) -> Self {
        let pr = PullRequest {
            repo: repo.into(),
            number: new.number,
            title: new.title,
            url: new.url,
            author: new.author,
            is_draft: new.is_draft,
            review_decision: match new.review {
                Review::NotTold => None,
                Review::Decision(decision) => decision,
            },
            created_at: new.created_at,
            updated_at: new.updated_at,
            merged_at: new.merged_at,
            closed_at: new.closed_at,
            ci: None,
            mergeable: None,
            inspected_at: None,
            station: None,
            station_since: None,
        };
        Self {
            tracked: TrackedPullRequest { pr, activity: Vec::new() },
            issues: Vec::new(),
            issues_at: None,
            timeline_at: None,
        }
    }

    /// Takes the new values, and keeps what the list from GitHub does not tell.
    fn update(self, new: Fetched) -> Self {
        let old = self.tracked.pr;
        let review_decision = match &new.review {
            Review::NotTold => old.review_decision,
            Review::Decision(decision) => decision.clone(),
        };
        let fresh = Self::new(&old.repo, new);
        let pr = PullRequest {
            review_decision,
            ci: old.ci,
            mergeable: old.mergeable,
            inspected_at: old.inspected_at,
            station: old.station,
            station_since: old.station_since,
            ..fresh.tracked.pr
        };
        Self { tracked: TrackedPullRequest { pr, activity: self.tracked.activity }, ..self }
    }

    /// Adds times of activity, in the order of time and without copies.
    fn add_activity(&mut self, times: impl IntoIterator<Item = Millis>) {
        let activity = &mut self.tracked.activity;
        activity.extend(times);
        activity.sort_unstable();
        activity.dedup();
        activity.drain(..activity.len().saturating_sub(MOST_ACTIVITY));
    }

    /// Moves an open pull request to its station. The wait starts at the move.
    /// For a first look, it starts at the last activity.
    fn settle(&mut self, now: Millis) {
        let pr = &mut self.tracked.pr;
        let next = Some(pr.find_station());
        if pr.closed_at.is_some() || next == pr.station {
            return;
        }
        let is_first = matches!(pr.station, None | Some(Station::Unknown));
        pr.station_since = Some(if is_first { pr.updated_at } else { now });
        pr.station = next;
    }

    fn block(&self) -> Block {
        (self.tracked.pr.repo.clone(), self.tracked.pr.number / BLOCK_SIZE)
    }

    fn name(&self) -> PrName {
        PrName { repo: self.tracked.pr.repo.clone(), number: self.tracked.pr.number }
    }
}

type Block = (String, u32);

#[derive(Debug, Default)]
pub struct Entries {
    by_repo: BTreeMap<String, BTreeMap<u32, Entry>>,
    changed: BTreeSet<Block>,
}

impl Entries {
    fn new(entries: impl IntoIterator<Item = Entry>) -> Self {
        let mut found = Self::default();
        for entry in entries {
            let PrName { repo, number } = entry.name();
            found.by_repo.entry(repo).or_default().insert(number, entry);
        }
        found
    }

    pub(super) fn load(blocks: impl IntoIterator<Item = String>) -> serde_json::Result<Self> {
        let blocks: Vec<Vec<Entry>> =
            blocks.into_iter().map(|body| serde_json::from_str(&body)).collect::<serde_json::Result<_>>()?;
        Ok(Self::new(blocks.into_iter().flatten()))
    }

    pub(super) fn import(entries: Vec<Entry>) -> Self {
        let changed = entries.iter().map(Entry::block).collect();
        Self { changed, ..Self::new(entries) }
    }

    pub(super) fn take_writes(&mut self) -> Vec<Write> {
        let changed = std::mem::take(&mut self.changed);
        changed
            .into_iter()
            .filter_map(|(repo, block)| {
                let first = block * BLOCK_SIZE;
                let entries: Vec<_> =
                    self.by_repo.get(&repo)?.range(first..first + BLOCK_SIZE).map(|(_, e)| e).collect();
                let body = serde_json::to_string(&entries).expect("an entry is valid JSON");
                Some(Write::PutBlock { repo, block, body })
            })
            .collect()
    }

    pub(super) fn remove_repo(&mut self, name: &str) {
        self.by_repo.remove(name);
        self.changed.retain(|(repo, _)| repo != name);
    }

    pub(super) fn save(&mut self, repo: &str, prs: Vec<Fetched>, now: Millis) {
        let list = self.by_repo.entry(repo.into()).or_default();
        for new in prs {
            let (number, updated_at) = (new.number, new.updated_at);
            let mut entry = match list.remove(&number) {
                Some(old) => old.update(new),
                None => Entry::new(repo, new),
            };
            entry.add_activity([updated_at]);
            entry.settle(now);
            self.changed.insert(entry.block());
            list.insert(number, entry);
        }
    }

    /// Changes a pull request. Does nothing when its repo was removed.
    fn change(&mut self, name: &PrName, change: impl FnOnce(&mut Entry)) {
        if let Some(entry) = self.by_repo.get_mut(&name.repo).and_then(|list| list.get_mut(&name.number)) {
            change(entry);
            self.changed.insert(entry.block());
        }
    }

    pub fn of_repo(&self, repo: &str) -> impl Iterator<Item = &Entry> {
        self.by_repo.get(repo).into_iter().flat_map(BTreeMap::values)
    }

    fn all(&self) -> impl Iterator<Item = &Entry> {
        self.by_repo.values().flat_map(BTreeMap::values)
    }

    /// The open pull requests. The ones with the oldest inspection go first, so all get their turn.
    #[must_use]
    pub fn to_inspect(&self, limit: usize) -> Vec<PrName> {
        let mut open: Vec<_> = self.all().filter(|e| e.tracked.pr.closed_at.is_none()).collect();
        open.sort_by_key(|e| e.tracked.pr.inspected_at);
        open.into_iter().take(limit).map(Entry::name).collect()
    }

    pub fn save_inspections(&mut self, found: Vec<Inspection>, now: Millis) {
        for new in found {
            let Some(entry) = self.by_repo.get_mut(&new.name.repo).and_then(|list| list.get_mut(&new.name.number))
            else {
                continue;
            };
            // A list read can close the pull request while the inspection runs.
            if entry.tracked.pr.closed_at.is_some() {
                continue;
            }
            let mut old = entry.tracked.pr.clone();
            let pr = &mut entry.tracked.pr;
            pr.is_draft = new.is_draft;
            pr.review_decision = new.review_decision;
            pr.ci = new.ci;
            pr.mergeable = new.mergeable;
            pr.inspected_at = Some(new.inspected_at);
            entry.settle(now);
            // Most inspections find only a new time. Then there is nothing to write.
            old.inspected_at = old.inspected_at.and(Some(new.inspected_at));
            if old != entry.tracked.pr {
                self.changed.insert(entry.block());
            }
        }
    }

    /// Merged pull requests whose issues the app did not read yet, newest first, with the time of the merge.
    #[must_use]
    pub fn without_issues(&self, limit: usize) -> Vec<(PrName, Millis)> {
        let unread = self.all().filter(|e| e.issues_at.is_none());
        let mut found: Vec<_> = unread.filter_map(|e| Some((e, e.tracked.pr.merged_at?))).collect();
        found.sort_by_key(|(_, merged_at)| Reverse(*merged_at));
        found.into_iter().take(limit).map(|(entry, merged_at)| (entry.name(), merged_at)).collect()
    }

    /// Saves issues, and marks all asked pull requests, so a refused one is not asked again and again.
    pub fn save_issues(&mut self, asked: &[(PrName, Millis)], found: Vec<(PrName, Vec<IssueLink>)>, now: Millis) {
        for (name, issues) in found {
            self.change(&name, |entry| entry.issues = issues);
        }
        for (name, _) in asked {
            self.change(name, |entry| entry.issues_at = Some(now));
        }
    }

    /// Pull requests that lived for `least_age` or longer, ended after `since`, and have no timeline yet.
    /// The open ones go first, then the newest.
    #[must_use]
    pub fn without_timeline(&self, least_age: Millis, since: Millis, now: Millis, limit: usize) -> Vec<PrName> {
        let end = |entry: &Entry| entry.tracked.pr.closed_at.unwrap_or(now);
        let mut found: Vec<_> = self
            .all()
            .filter(|e| e.timeline_at.is_none() && end(e) - e.tracked.pr.created_at >= least_age && end(e) > since)
            .collect();
        found.sort_by_key(|e| Reverse(e.tracked.pr.closed_at.unwrap_or(Millis::MAX)));
        found.into_iter().take(limit).map(Entry::name).collect()
    }

    /// Saves timelines, and marks all asked pull requests, so a refused one is not asked again and again.
    pub fn save_timelines(&mut self, asked: &[PrName], found: Vec<(PrName, Vec<Millis>)>, now: Millis) {
        for (name, times) in found {
            self.change(&name, |entry| entry.add_activity(times));
        }
        for name in asked {
            self.change(name, |entry| entry.timeline_at = Some(now));
        }
    }
}
