//! Runs the engine again and again, and tells the open pages about each change.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use mergefloor_core::{
    Millis,
    quota::{Quotas, Way},
    span::{HOUR, MINUTE},
};
use mergefloor_github::{Engine, Next, Spent, now};
use serde::Serialize;
use tokio::{
    sync::{Notify, broadcast},
    time::{MissedTickBehavior, interval, sleep},
};
use tracing::warn;

use crate::{database::Database, token::TokenSource};

/// The time between two checks while nobody looks.
const IDLE: Millis = 5 * MINUTE;
const QUOTA_SAMPLE: Duration = Duration::from_secs(60);
const EVENTS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The data changed, so a page reads it again.
    Change,
    /// Only the state of the sync changed.
    Status,
}

#[derive(Debug, Clone, Copy, Default)]
struct Progress {
    is_running: bool,
    next_at: Option<Millis>,
    paused_until: Option<Millis>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    running: bool,
    checked_at: Option<Millis>,
    next_at: Option<Millis>,
    paused_until: Option<Millis>,
    spent_last_hour: Spent,
    hourly_budget: u32,
    quotas: Option<Quotas>,
    way: Option<Way>,
}

#[derive(Debug)]
pub struct Runner {
    pub engine: Engine,
    database: Mutex<Database>,
    token: TokenSource,
    live: Millis,
    hourly_budget: u32,
    progress: Mutex<Progress>,
    events: broadcast::Sender<Event>,
    /// Someone asked for a sync.
    wanted: Notify,
    /// A page with the live view opened.
    watched: Notify,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Runner {
    pub fn new(engine: Engine, database: Database, token: TokenSource, live_seconds: u32, hourly_budget: u32) -> Self {
        Self {
            engine,
            database: Mutex::new(database),
            token,
            live: Millis::from(live_seconds) * 1000,
            hourly_budget,
            progress: Mutex::default(),
            events: broadcast::channel(EVENTS).0,
            wanted: Notify::new(),
            watched: Notify::new(),
        }
    }

    /// Reports each change until the receiver goes away. The first one starts live checks.
    pub fn watch(&self) -> broadcast::Receiver<Event> {
        let receiver = self.events.subscribe();
        self.watched.notify_one();
        receiver
    }

    /// Starts a sync. A call during a sync adds one more, so a new repo is not missed.
    pub fn sync(&self) {
        self.wanted.notify_one();
    }

    pub fn status(&self) -> Status {
        let progress = *lock(&self.progress);
        let state = self.engine.state();
        Status {
            running: progress.is_running,
            checked_at: state.checked_at,
            next_at: progress.next_at,
            paused_until: progress.paused_until.filter(|until| *until > now()),
            spent_last_hour: self.engine.github.spent_last_hour(),
            hourly_budget: self.hourly_budget,
            quotas: state.quotas,
            way: self.engine.github.way(),
        }
    }

    /// Saves the changes of the store. After a failure, the next save has them again.
    pub fn save(&self) -> anyhow::Result<()> {
        let mut database = lock(&self.database);
        let writes = self.engine.store().take_writes();
        let result = database.save(&writes);
        if result.is_err() {
            self.engine.store().put_back(writes);
        }
        Ok(result?)
    }

    /// Gives the engine a fresh token. A failure is not fatal, because the person can sign in later.
    pub async fn refresh_token(&self) {
        match self.token.read().await {
            Ok(token) => self.engine.github.set_token(&token),
            Err(error) => warn!("No GitHub token: {error:#}"),
        }
    }

    fn change_progress(&self, change: impl FnOnce(&mut Progress)) {
        change(&mut lock(&self.progress));
        self.emit(Event::Status);
    }

    fn emit(&self, event: Event) {
        // An error means that no page is open.
        let _ = self.events.send(event);
    }

    /// Runs until the database fails. Then a restart is better than data that is only in memory.
    pub async fn run(&self) -> anyhow::Error {
        let result = tokio::select! {
            result = self.sync_forever() => result,
            result = self.sample_quotas() => result,
        };
        match result {
            Ok(never) => match never {},
            Err(error) => error.context("Cannot save the data"),
        }
    }

    async fn sample_quotas(&self) -> anyhow::Result<std::convert::Infallible> {
        let mut timer = interval(QUOTA_SAMPLE);
        timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            timer.tick().await;
            if self.engine.read_quotas().await.is_ok() {
                self.save()?;
                self.emit(Event::Status);
            }
        }
    }

    async fn sync_forever(&self) -> anyhow::Result<std::convert::Infallible> {
        loop {
            self.change_progress(|progress| progress.is_running = true);
            let mut cost = 0;
            let paused_until = loop {
                self.refresh_token().await;
                let step = self.engine.step().await;
                cost += step.cost;
                self.save()?;
                self.emit(Event::Change);
                if let Some(error) = &step.error {
                    warn!("Sync stopped: {error}");
                }
                match step.next {
                    Next::Now => {}
                    Next::Idle => break None,
                    Next::At(until) => break Some(until),
                }
            };
            self.wait(cost, paused_until).await;
        }
    }

    /// Waits until the next check. A costly check gets a longer wait, so the hourly budget holds.
    async fn wait(&self, cost: u32, paused_until: Option<Millis>) {
        let ended = now();
        let for_budget = Millis::from(cost) * HOUR / Millis::from(self.hourly_budget);
        loop {
            let shortest = if self.events.receiver_count() > 0 { self.live } else { IDLE };
            let next_at = (ended + for_budget.max(shortest)).max(paused_until.unwrap_or_default());
            self.change_progress(|progress| {
                *progress = Progress { is_running: false, next_at: Some(next_at), paused_until };
            });
            let rest = Duration::from_millis((next_at - now()).max(0) as u64);
            tokio::select! {
                () = sleep(rest) => return,
                () = self.wanted.notified() => return,
                // A new watcher makes the wait shorter.
                () = self.watched.notified() => {}
            }
        }
    }
}
