//! Keeps a store up to date in small steps. Each step makes a limited count of requests,
//! because one run of a Worker has a limit. The next step goes on where the last one stopped.

mod catalog;
mod reads;

use std::sync::{Mutex, MutexGuard, PoisonError};

use mergefloor_core::{
    Millis,
    limits::Limits,
    quota::{Quotas, Way},
    repos::Area,
    span::{HISTORY, HOUR, MINUTE},
    store::Store,
};
use serde::{Deserialize, Serialize};

use crate::{Error, GitHub, Result, now};
use catalog::Catalog;

const STATE: &str = "sync";
/// The longest wait after errors.
const LONGEST_WAIT: Millis = HOUR;
/// The wait doubles at most this many times.
const MOST_DOUBLES: u32 = 6;

/// Where the list of repos comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The repos that a person chose, by name or by pattern.
    Person,
    /// All repos of an installation of the GitHub App.
    Installation,
}

/// How much the engine reads, and how often.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    pub source: Source,
    /// The most requests in one step.
    pub requests: usize,
    /// Checks all repos for changes.
    pub check: Millis,
    /// Inspects the open pull requests after a change.
    pub inspect: Millis,
    /// Inspects the open pull requests, also without a change.
    pub full_inspect: Millis,
    pub repo_list: Millis,
    pub quota_sample: Millis,
}

impl Pace {
    /// A server for one person. It has no webhooks, so it asks often.
    pub const SERVER: Self = Self {
        source: Source::Person,
        requests: 100,
        check: 0,
        inspect: 3 * MINUTE,
        full_inspect: 3 * MINUTE,
        repo_list: HOUR / 2,
        quota_sample: MINUTE,
    };
    /// A Cloudflare Worker on the free plan. One run can make 50 requests, and webhooks tell what changed.
    /// The host needs some requests for its tokens.
    pub const WORKER: Self = Self {
        source: Source::Installation,
        requests: 36,
        check: HOUR / 2,
        inspect: 2 * MINUTE,
        full_inspect: HOUR / 2,
        repo_list: 6 * HOUR,
        quota_sample: 5 * MINUTE,
    };
}

/// What the engine remembers between two steps. All times are None before the first one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncState {
    pub repos_at: Option<Millis>,
    pub checked_at: Option<Millis>,
    pub inspected_at: Option<Millis>,
    /// A webhook told that a pull request changed.
    pub wants_inspection: bool,
    pub sampled_at: Option<Millis>,
    pub quotas: Option<Quotas>,
    pub failures: u32,
    pub stepped_at: Option<Millis>,
}

/// When the next step must start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// More work waits.
    Now,
    /// All data is up to date. The host decides how long it waits.
    Idle,
    /// GitHub asked for a wait, or did not answer.
    At(Millis),
}

#[derive(Debug)]
pub struct Step {
    pub next: Next,
    /// The points that count against an hourly budget. The first read of a repo does not count, because it occurs once.
    pub cost: u32,
    /// The text of the error that stopped the step.
    pub error: Option<String>,
}

/// The requests that a step can still make.
struct Budget(usize);

impl Budget {
    fn take(&mut self, count: usize) -> bool {
        let is_enough = self.0 >= count;
        if is_enough {
            self.0 -= count;
        }
        is_enough
    }
}

#[derive(Debug)]
pub struct Engine {
    pub github: GitHub,
    pace: Pace,
    store: Mutex<Store>,
    catalog: Catalog,
}

fn is_due(last: Option<Millis>, every: Millis, now: Millis) -> bool {
    last.is_none_or(|last| now - last >= every)
}

impl Engine {
    #[must_use]
    pub fn new(github: GitHub, store: Store, pace: Pace) -> Self {
        Self { github, pace, store: Mutex::new(store), catalog: Catalog::default() }
    }

    /// The store. Never keep it during a wait.
    pub fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn state(&self) -> SyncState {
        self.store().docs.get(STATE).unwrap_or_default()
    }

    fn change_state(&self, change: impl FnOnce(&mut SyncState)) {
        self.store().docs.change(STATE, change);
    }

    /// Makes the next step look for changes in all repos, and inspect the open pull requests.
    pub fn check_soon(&self) {
        self.change_state(|state| (state.checked_at, state.wants_inspection) = (None, true));
    }

    /// Makes the next step read the list of repos, and check all repos.
    pub fn forget_repo_list(&self) {
        self.catalog.forget();
        self.change_state(|state| (state.repos_at, state.checked_at) = (None, None));
    }

    /// The areas of a person. `owner` is empty on a server for one person.
    pub fn set_areas(&self, owner: &str, areas: &[Area]) {
        self.store().set_areas(owner, areas);
    }

    /// The highest values that a person accepts. `owner` is empty on a server for one person.
    pub fn set_limits(&self, owner: &str, limits: &Limits) {
        self.store().set_limits(owner, limits);
    }

    /// Reads the quotas, and saves a sample for the graph when it is time.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn read_quotas(&self) -> Result<()> {
        let quotas = self.github.quotas().await?;
        let now = now();
        let is_due = is_due(self.state().sampled_at, self.pace.quota_sample, now);
        if is_due {
            self.store().save_quotas(now, quotas);
        }
        self.change_state(|state| {
            state.quotas = Some(quotas);
            state.sampled_at = if is_due { Some(now) } else { state.sampled_at };
        });
        Ok(())
    }

    /// Runs one step. The host then saves the writes of the store.
    pub async fn step(&self) -> Step {
        let mut free = 0;
        let before = self.github.spent();
        let result = self.work(&mut free).await;
        let now = now();
        let (next, error) = match result {
            Ok(next) => (next, None),
            Err(Error::RateLimited { is_one_quota: true, .. }) if self.can_go_on() => (Next::Now, None),
            Err(error) => {
                let failures = self.state().failures;
                let wait = (MINUTE << failures.min(MOST_DOUBLES)).min(LONGEST_WAIT);
                let until = if let Error::RateLimited { until, .. } = error { until } else { now + wait };
                (Next::At(until), Some(error.to_string()))
            }
        };
        self.change_state(|state| {
            state.failures = if error.is_some() { state.failures + 1 } else { 0 };
            state.stepped_at = Some(now);
        });
        Step { next, cost: (self.github.spent() - before).saturating_sub(free), error }
    }

    /// Tells if the engine can read now. An installation has too many repos for REST, which reads them one by one.
    fn can_go_on(&self) -> bool {
        match self.github.way() {
            Some(Way::GraphQl) => true,
            Some(Way::Rest) => self.pace.source == Source::Person,
            None => false,
        }
    }

    /// `free` counts the points that do not count against the budget.
    async fn work(&self, free: &mut u32) -> Result<Next> {
        // The quotas decide which API the step uses.
        self.read_quotas().await?;
        if !self.can_go_on() {
            let until = match self.pace.source {
                Source::Person => self.github.resumes_at(),
                Source::Installation => self.state().quotas.map_or(now(), |quotas| quotas.graphql.reset_at),
            };
            return Ok(Next::At(until));
        }
        let mut budget = Budget(self.pace.requests);
        let start = self.github.spent();
        self.read_repo_list(&mut budget).await?;
        *free += self.github.spent() - start;
        self.check(&mut budget).await?;
        if !self.read_changed(&mut budget).await? {
            return Ok(Next::Now);
        }
        let start = self.github.spent();
        let is_done = self.read_new(&mut budget, now() - HISTORY).await;
        *free += self.github.spent() - start;
        // REST needs two requests for each pull request in the other reads, so they wait for GraphQL.
        if !is_done? {
            return Ok(Next::Now);
        }
        if self.github.way() != Some(Way::GraphQl) {
            return Ok(Next::Idle);
        }
        if !self.inspect(&mut budget).await? {
            return Ok(Next::Now);
        }
        let start = self.github.spent();
        let is_done = self.read_details(&mut budget).await;
        *free += self.github.spent() - start;
        Ok(if is_done? { Next::Idle } else { Next::Now })
    }
}
