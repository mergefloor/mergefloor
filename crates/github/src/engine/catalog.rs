//! The repos that the engine tracks.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

use mergefloor_core::{Millis, repos::RepoFilter};

use super::{Budget, Engine, Source, is_due};
use crate::{AvailableRepo, Result, now};

/// The names that a person chose.
const CHOSEN: &str = "chosen";
/// The patterns that a person chose.
const PATTERNS: &str = "patterns";
/// The most pages of a repo list that one step reads.
const LIST_REQUESTS: usize = 16;

type List = Arc<Vec<AvailableRepo>>;

/// The last list of all repos that the person can read.
#[derive(Debug, Default)]
pub struct Catalog(Mutex<Option<(Millis, List)>>);

impl Catalog {
    fn set(&self, value: Option<(Millis, List)>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = value;
    }

    fn get(&self) -> Option<(Millis, List)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn forget(&self) {
        self.set(None);
    }
}

impl Engine {
    /// All repos that the person can read. The answer can be as old as the repo list.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn available(&self) -> Result<List> {
        if let Some((at, list)) = self.catalog.get()
            && !is_due(Some(at), self.pace.repo_list, now())
        {
            return Ok(list);
        }
        let list = Arc::new(self.github.available_repos().await?);
        self.catalog.set(Some((now(), list.clone())));
        Ok(list)
    }

    fn list(&self, key: &str) -> Vec<String> {
        self.store().docs.get(key).unwrap_or_default()
    }

    fn change_list(&self, key: &str, name: &str, is_in: bool) {
        self.store().docs.change(key, |list: &mut Vec<String>| {
            list.retain(|old| !old.eq_ignore_ascii_case(name));
            if is_in {
                list.push(name.into());
                list.sort_by_key(|name| name.to_lowercase());
            }
        });
    }

    pub fn patterns(&self) -> Vec<String> {
        self.list(PATTERNS)
    }

    /// Adds or removes a pattern. Call `apply_choice` after it.
    pub fn set_pattern(&self, pattern: &str, is_in: bool) {
        self.change_list(PATTERNS, pattern, is_in);
    }

    /// Adds or removes one repo. Call `apply_choice` after it.
    pub fn set_chosen(&self, repo: &str, is_in: bool) {
        self.change_list(CHOSEN, repo, is_in);
    }

    /// Tracks the chosen repos and all repos that match a pattern, and no others.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn apply_choice(&self) -> Result<()> {
        let list = self.available().await?;
        // Read the choice after the wait, because the person can change it during the wait.
        let (chosen, patterns) = (self.list(CHOSEN), self.patterns());
        let filter = RepoFilter::new(&patterns.join(","));
        let mut wanted: BTreeMap<_, _> = {
            let store = self.store();
            let topics = |name: &String| store.repo(name).map(|r| r.tracked.topics.clone()).unwrap_or_default();
            chosen.into_iter().map(|name| (name.clone(), topics(&name))).collect()
        };
        for repo in list.iter() {
            if wanted.contains_key(&repo.name) || (!patterns.is_empty() && filter.matches(&repo.name, "")) {
                wanted.insert(repo.name.clone(), repo.topics.clone());
            }
        }
        self.store().set_repos(wanted);
        Ok(())
    }

    pub(super) async fn read_repo_list(&self, budget: &mut Budget) -> Result<()> {
        let started = now();
        if !is_due(self.state().repos_at, self.pace.repo_list, started) || !budget.take(LIST_REQUESTS) {
            return Ok(());
        }
        match self.pace.source {
            Source::Person => self.apply_choice().await?,
            Source::Installation => {
                let repos = self.github.installed_repos().await?;
                self.store().set_repos(repos.into_iter().map(|repo| (repo.name, repo.topics)));
            }
        }
        self.change_state(|state| state.repos_at = Some(started));
        Ok(())
    }
}
