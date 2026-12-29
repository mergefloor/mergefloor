//! All data of one installation. Each installation has its own object, and each object has its own database.

mod answers;
mod storage;

use std::{
    cell::{Cell, RefCell},
    sync::Arc,
    time::Duration,
};

use axum::http::StatusCode;
use mergefloor_core::{
    Millis,
    repos::read_areas,
    span::{DAY, MINUTE},
    store::limits::read_limits,
};
use mergefloor_github::{Engine, Error, GitHub, InstallationToken, Next, Pace, now};
use serde::{Deserialize, Serialize};
use worker::{DurableObject, Env, Request, Response, State, console_error, durable_object};

use crate::{
    command::{Asker, Change, Command},
    problem::{Problem, Result},
    settings::{is_allowed, signed_app},
};
use storage::Rows;

/// Many webhooks arrive together. One step reads them all, because each step reads and writes many rows.
const WEBHOOK_WAIT: Millis = MINUTE;
/// The shortest time between two reads that people ask for. Each one costs points and rows for the whole account.
const REFRESH: Millis = MINUTE;
const NEXT_STEP: Millis = 1000;

const OWNER: &str = "owner";
const SCHEDULE: &str = "schedule";
const REFRESHED: &str = "refreshedAt";
const ACCESS_KEYS: &str = "access:";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Owner {
    installation: u64,
    account: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Schedule {
    has_more: bool,
    next_at: Option<Millis>,
    paused_until: Option<Millis>,
    /// The count is here, because each step writes the schedule anyway. So it needs no row of its own.
    #[serde(default)]
    rows: Rows,
}

type Answer = (StatusCode, String);

fn denied() -> Problem {
    Problem::refused(StatusCode::FORBIDDEN, "You have no access to this account")
}

fn over_limit() -> Problem {
    let text = "This account used its free limit for today. It works again at 00:00 UTC.";
    Problem::refused(StatusCode::TOO_MANY_REQUESTS, text)
}

fn ok(body: &impl Serialize) -> Result<Answer> {
    Ok((StatusCode::OK, serde_json::to_string(body)?))
}

#[durable_object]
pub struct AccountData {
    state: State,
    env: Env,
    /// Empty until the first request. A removal replaces it, so a read that still runs writes to the old one.
    engine: RefCell<Option<Arc<Engine>>>,
    token: RefCell<Option<InstallationToken>>,
    /// Read and written rows that are not in the count of the day yet.
    uncounted: Cell<(usize, usize)>,
    /// A webhook arrived during a step, or between two steps that follow each other at once.
    is_noted: Cell<bool>,
}

impl DurableObject for AccountData {
    fn new(state: State, env: Env) -> Self {
        Self {
            state,
            env,
            engine: RefCell::default(),
            token: RefCell::default(),
            uncounted: Cell::default(),
            is_noted: Cell::default(),
        }
    }

    async fn fetch(&self, mut request: Request) -> worker::Result<Response> {
        let command = request.json().await?;
        let (status, body) = self.answer(command).await.unwrap_or_else(Problem::into_json);
        Ok(Response::ok(body)?.with_status(status.as_u16()))
    }

    async fn alarm(&self) -> worker::Result<Response> {
        if let Err(problem) = self.step().await {
            console_error!("Step failed: {problem:?}");
            self.state.storage().set_alarm(Duration::from_secs(300)).await?;
        }
        Response::empty()
    }
}

impl AccountData {
    async fn answer(&self, command: Command) -> Result<Answer> {
        // Most webhooks need no data, and a load of all data reads hundreds of rows.
        if let Command::Change(Change { repos: false }) = command {
            self.wake().await?;
            return ok(&());
        }
        let engine = self.engine()?;
        match command {
            Command::Begin { installation, account } => {
                let owner = Owner { installation, account };
                engine.store().docs.set(OWNER, &owner);
                self.save(&engine)?;
                if self.state.storage().get_alarm().await?.is_none() {
                    self.state.storage().set_alarm(Duration::ZERO).await?;
                }
                ok(&())
            }
            Command::Dashboard { asker, query } => {
                let visible = self.visible_repos(&engine, &asker).await?;
                self.save(&engine)?;
                answers::dashboard(&engine, &asker, &query, &visible)
            }
            Command::SetAreas { asker, areas } => {
                self.visible_repos(&engine, &asker).await?;
                let areas = read_areas(&areas).map_err(|e| Problem::refused(StatusCode::BAD_REQUEST, e.to_string()))?;
                if self.is_over_limit(&engine, now()) {
                    return Err(over_limit());
                }
                engine.set_areas(&asker.user.to_string(), &areas);
                self.save(&engine)?;
                ok(&areas)
            }
            Command::SetLimits { asker, limits } => {
                self.visible_repos(&engine, &asker).await?;
                let limits =
                    read_limits(&limits).map_err(|e| Problem::refused(StatusCode::BAD_REQUEST, e.to_string()))?;
                if self.is_over_limit(&engine, now()) {
                    return Err(over_limit());
                }
                engine.store().set_limits(&asker.user.to_string(), &limits);
                self.save(&engine)?;
                ok(&limits)
            }
            Command::Refresh { asker } => self.refresh(&engine, &asker).await,
            Command::Forget { user } => {
                engine.store().docs.remove(&format!("{ACCESS_KEYS}{user}"));
                self.save(&engine)?;
                ok(&())
            }
            Command::Change(_) => {
                if engine.store().docs.has(OWNER) {
                    self.forget_repos(&engine).await?;
                }
                ok(&())
            }
            Command::Wipe => {
                self.wipe().await?;
                ok(&())
            }
            Command::Rows => self.rows(&engine),
        }
    }

    async fn refresh(&self, engine: &Arc<Engine>, asker: &Asker) -> Result<Answer> {
        self.visible_repos(engine, asker).await?;
        let now = now();
        if self.is_over_limit(engine, now) {
            return Err(over_limit());
        }
        let last: Option<Millis> = engine.store().docs.get(REFRESHED);
        if last.is_none_or(|last| now - last >= REFRESH) {
            {
                let mut store = engine.store();
                store.docs.set(REFRESHED, &now);
                // Ask GitHub again what this person can see. The others keep their answer until it is old.
                store.docs.remove(&format!("{ACCESS_KEYS}{}", asker.user));
            }
            engine.forget_repo_list();
            engine.check_soon();
            self.save(engine)?;
            self.wake().await?;
        }
        Ok((StatusCode::ACCEPTED, "{}".into()))
    }

    /// The installed repos changed, so the app reads their list again, and asks again what people can see.
    async fn forget_repos(&self, engine: &Arc<Engine>) -> Result<()> {
        engine.forget_repo_list();
        {
            let mut store = engine.store();
            let people: Vec<_> = store.docs.keys(ACCESS_KEYS).map(|user| format!("{ACCESS_KEYS}{user}")).collect();
            for key in people {
                store.docs.remove(&key);
            }
        }
        self.save(engine)?;
        self.wake().await
    }

    /// Makes the next step come soon, except when the account must wait. The step sees that it comes before its
    /// time, and looks for changes. So the alarm is the note, and Cloudflare keeps it when it removes the object
    /// from memory, which occurs some seconds after a request.
    async fn wake(&self) -> Result<()> {
        self.is_noted.set(true);
        let wait = self.env.var("WEBHOOK_WAIT_MS").ok().and_then(|text| text.to_string().parse().ok());
        let (now, wait) = (now(), wait.unwrap_or(WEBHOOK_WAIT));
        if self.state.storage().get_alarm().await?.is_some_and(|next| next <= now + wait) {
            return Ok(());
        }
        let Some(schedule) = self.saved_schedule()? else { return Ok(()) };
        if schedule.paused_until.is_none_or(|until| until <= now) {
            self.state.storage().set_alarm(Duration::from_millis(wait as u64)).await?;
        }
        Ok(())
    }

    /// Deletes all data of this installation.
    async fn wipe(&self) -> Result<()> {
        // First, so that a step that waits for GitHub cannot write its data back after the delete.
        self.engine.take();
        self.token.take();
        self.state.storage().delete_alarm().await?;
        self.state.storage().delete_all().await?;
        // A request during the delete can load the old data, so forget it again.
        self.engine.take();
        Ok(())
    }

    /// Gives the engine a token of the installation. False when the app is not installed any more.
    async fn refresh_token(&self, engine: &Engine, installation: u64) -> Result<bool> {
        let known = self.token.borrow().clone().filter(|token| token.expires_at > now() + 5 * MINUTE);
        let token = if let Some(token) = known {
            token
        } else {
            let github = GitHub::default();
            github.set_token(&signed_app(&self.env)?);
            match github.installation_token(installation).await {
                Ok(token) => token,
                Err(Error::Refused { status: 404, .. }) => return Ok(false),
                Err(error) => return Err(error.into()),
            }
        };
        engine.github.set_token(&token.token);
        *self.token.borrow_mut() = Some(token);
        Ok(true)
    }

    async fn step(&self) -> Result<()> {
        let engine = self.engine()?;
        let Some(owner) = engine.store().docs.get::<Owner>(OWNER) else { return Ok(()) };
        // An account that is not allowed any more makes no reads. Its next sign-in or webhook can start them again.
        if !is_allowed(&self.env, &owner.account)? {
            return Ok(());
        }
        if !self.refresh_token(&engine, owner.installation).await? {
            return self.wipe().await;
        }
        let schedule: Schedule = engine.store().docs.get(SCHEDULE).unwrap_or_default();
        let is_early = schedule.next_at.is_some_and(|planned| now() < planned - NEXT_STEP);
        // A pause can hide webhooks, so the first step after it looks for changes too.
        if self.is_noted.take() || is_early || schedule.paused_until.is_some() {
            engine.check_soon();
        }
        let step = engine.step().await;
        if let Some(error) = &step.error {
            console_error!("Step stopped: {error}");
        }
        if !self.engine.borrow().as_ref().is_some_and(|current| Arc::ptr_eq(current, &engine)) {
            return Ok(());
        }
        // Before the check of the limit, so that it sees the rows of this step.
        self.save_data(&engine)?;
        let now = now();
        let mut paused_until = if let Next::At(until) = step.next { Some(until) } else { None };
        // Stop until midnight UTC, so one customer cannot use up the day of the others.
        if self.is_over_limit(&engine, now) {
            paused_until = paused_until.max(Some((now / DAY + 1) * DAY + MINUTE));
        }
        let wait = if step.next == Next::Now {
            NEXT_STEP
        } else if engine.state().wants_inspection {
            Pace::WORKER.inspect
        } else {
            Pace::WORKER.check
        };
        let next_at = paused_until.unwrap_or(now + wait).max(now + NEXT_STEP);
        engine.store().docs.change(SCHEDULE, |schedule: &mut Schedule| {
            schedule.has_more = step.next == Next::Now;
            schedule.next_at = Some(next_at);
            schedule.paused_until = paused_until;
        });
        self.save_count(&engine)?;
        // A webhook during the step can ask for an earlier run.
        if self.state.storage().get_alarm().await?.is_none_or(|asked| asked > next_at) {
            self.state.storage().set_alarm(Duration::from_millis((next_at - now) as u64)).await?;
        }
        Ok(())
    }
}
