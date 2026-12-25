//! The reads of a step. Each one gives false when the requests of the step end first.

use mergefloor_core::{
    Millis,
    span::{DAY, HISTORY, HOUR, MINUTE},
    store::{Progress, Repo},
};

use super::{Budget, Engine, is_due};
use crate::{
    Error, Result,
    graphql::{INSPECT_BATCH, ISSUES_BATCH, TIMELINE_BATCH, UPDATES_BATCH},
    now,
};

/// A changed repo has one or two pages. One with more goes back to the first read, which can stop and go on.
const CHANGE_PAGES: usize = 3;
/// An update in the same second as the last read can hide behind an equal time, so check such a repo again.
const SETTLE: Millis = MINUTE / 6;
/// The wait before the app reads a repo again that GitHub refused.
const RETRY: Millis = HOUR / 2;
const MOST_INSPECTIONS: usize = 1000;
const MOST_ISSUES: usize = 1000;
const MOST_TIMELINES: usize = 300;

fn may_try(repo: &Repo, now: Millis) -> bool {
    is_due(repo.failed_at, RETRY, now)
}

impl Engine {
    /// Finds the repos that changed since their last read.
    pub(super) async fn check(&self, budget: &mut Budget) -> Result<()> {
        let started = now();
        if !is_due(self.state().checked_at, self.pace.check, started) {
            return Ok(());
        }
        let known: Vec<_> = {
            let store = self.store();
            store.repos().filter(|r| r.tracked.watermark.is_some()).map(|r| r.tracked.name.clone()).collect()
        };
        if !known.is_empty() && budget.take(known.len().div_ceil(UPDATES_BATCH)) {
            let updates = self.github.last_updates(&known).await?;
            let mut store = self.store();
            for name in &known {
                store.change_repo(name, |repo| {
                    let (newest, read) = (updates.get(name), repo.tracked.watermark.unwrap_or_default());
                    let is_settled = repo.tracked.synced_at.is_some_and(|synced| synced - read > SETTLE);
                    if newest.is_some_and(|newest| newest.unwrap_or_default() <= read) && is_settled {
                        (repo.tracked.synced_at, repo.tracked.error) = (Some(started), None);
                    } else if may_try(repo, started) {
                        repo.is_dirty = true;
                    }
                });
            }
        }
        self.change_state(|state| state.checked_at = Some(started));
        Ok(())
    }

    /// Reads the changes of all repos that have some.
    pub(super) async fn read_changed(&self, budget: &mut Budget) -> Result<bool> {
        let dirty: Vec<_> = {
            let store = self.store();
            let dirty = store.repos().filter(|r| r.is_dirty);
            dirty.filter_map(|r| Some((r.tracked.name.clone(), r.tracked.watermark?))).collect()
        };
        for (name, watermark) in dirty {
            if !budget.take(CHANGE_PAGES) {
                return Ok(false);
            }
            // Remove the mark first. A webhook during the read then sets it again.
            self.store().change_repo(&name, |repo| repo.is_dirty = false);
            let result = self.read_changes_of(&name, watermark).await;
            self.note_refusal(&name, result)?;
        }
        Ok(true)
    }

    async fn read_changes_of(&self, name: &str, watermark: Millis) -> Result<()> {
        let mut found = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..CHANGE_PAGES {
            let (prs, next) = self.github.pr_page(name, false, cursor.as_deref()).await?;
            let is_last = prs.last().is_none_or(|pr| pr.updated_at < watermark);
            found.extend(prs);
            cursor = next.filter(|_| !is_last);
            if cursor.is_none() {
                break;
            }
        }
        let mut store = self.store();
        if cursor.is_some() {
            store.change_repo(name, |repo| repo.tracked.watermark = None);
            return Ok(());
        }
        let newest = found.iter().map(|pr| pr.updated_at).fold(watermark, Millis::max);
        // A page can repeat a pull request of the page before it. The first one is the newest, so save it last.
        found.reverse();
        store.save_prs(name, found, now());
        store.change_repo(name, |repo| (repo.tracked.watermark, repo.failed_at) = (Some(newest), None));
        Ok(())
    }

    /// Reads the repos that have no complete read yet.
    pub(super) async fn read_new(&self, budget: &mut Budget, since: Millis) -> Result<bool> {
        let new: Vec<_> = {
            let (store, now) = (self.store(), now());
            let new = store.repos().filter(|r| r.tracked.watermark.is_none() && may_try(r, now));
            new.map(|r| r.tracked.name.clone()).collect()
        };
        for name in new {
            loop {
                if !budget.take(1) {
                    return Ok(false);
                }
                let result = self.read_new_page(&name, since).await;
                if self.note_refusal(&name, result)?.unwrap_or(true) {
                    break;
                }
            }
        }
        Ok(true)
    }

    /// Reads one page of a new repo. Gives true after the last one.
    async fn read_new_page(&self, name: &str, since: Millis) -> Result<bool> {
        let Some(progress) = self.store().repo(name).map(|repo| repo.progress.clone()) else { return Ok(true) };
        let open_only = !progress.open_done;
        let (prs, next) = self.github.pr_page(name, open_only, progress.cursor.as_deref()).await?;
        let (first, last) = (prs.first().map(|pr| pr.updated_at), prs.last().map(|pr| pr.updated_at));
        let cursor = next.filter(|_| open_only || last.is_some_and(|last| last >= since));
        let is_done = !open_only && cursor.is_none();
        let mut store = self.store();
        store.save_prs(name, prs, now());
        store.change_repo(name, |repo| {
            repo.failed_at = None;
            let newest = progress.newest.or(first.filter(|_| !open_only));
            if is_done {
                repo.tracked.watermark = Some(newest.unwrap_or(since));
                repo.progress = Progress::default();
                // Pull requests can change during a long first read, so read the changes once more.
                repo.is_dirty = true;
            } else {
                repo.progress = Progress { open_done: progress.open_done || cursor.is_none(), cursor, newest };
            }
        });
        Ok(is_done)
    }

    /// One refused repo must not stop the others. A rate limit, or a GitHub that does not answer, stops the step.
    fn note_refusal<T>(&self, name: &str, result: Result<T>) -> Result<Option<T>> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(error @ (Error::Refused { status: ..500, .. } | Error::Query(_) | Error::Format(_))) => {
                self.store().change_repo(name, |repo| {
                    (repo.tracked.error, repo.failed_at) = (Some(error.to_string()), Some(now()));
                });
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Inspects the open pull requests when it is time.
    pub(super) async fn inspect(&self, budget: &mut Budget) -> Result<bool> {
        let (state, started) = (self.state(), now());
        let every = if state.wants_inspection { self.pace.inspect } else { self.pace.full_inspect };
        if !is_due(state.inspected_at, every, started) {
            return Ok(true);
        }
        let open = self.store().entries().to_inspect(MOST_INSPECTIONS);
        if !budget.take(open.len().div_ceil(INSPECT_BATCH)) {
            return Ok(false);
        }
        // Set the time first, so a failed inspection also waits the full time.
        self.change_state(|state| (state.inspected_at, state.wants_inspection) = (Some(started), false));
        let found = self.github.inspect(&open).await?;
        self.store().entries_mut().save_inspections(found, now());
        Ok(true)
    }

    /// Reads the closed issues and the old activity. Each pull request needs this once.
    pub(super) async fn read_details(&self, budget: &mut Budget) -> Result<bool> {
        let limit = MOST_ISSUES.min(budget.0 * ISSUES_BATCH);
        let merged = self.store().entries().without_issues(limit);
        if !merged.is_empty() {
            budget.take(merged.len().div_ceil(ISSUES_BATCH));
            let found = self.github.issues(&merged).await?;
            self.store().entries_mut().save_issues(&merged, found, now());
        }
        let (limit, now) = (MOST_TIMELINES.min(budget.0 * TIMELINE_BATCH), now());
        let old = self.store().entries().without_timeline(DAY, now - HISTORY, now, limit);
        if !old.is_empty() {
            budget.take(old.len().div_ceil(TIMELINE_BATCH));
            let found = self.github.timelines(&old).await?;
            self.store().entries_mut().save_timelines(&old, found, now);
        }
        // Look again after a read, because more can wait.
        Ok(merged.is_empty() && old.is_empty() && budget.0 > 0)
    }
}
