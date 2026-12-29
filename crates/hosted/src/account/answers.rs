//! What a person can see, and the answer for the page.

use std::{collections::HashSet, result::Result as StdResult, sync::Arc};

use axum::http::StatusCode;
use mergefloor_core::{
    Millis,
    dashboard::{self, Query, build_dashboard},
    error::{AREAS_NOT_READABLE, Kind, LIMITS_NOT_READABLE, ReadError},
    path::read_path,
    span::{HOUR, MINUTE},
};
use mergefloor_github::{Engine, Error, GitHub, now};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use super::{ACCESS_KEYS, AccountData, Answer, OWNER, Owner, SCHEDULE, Schedule, denied, ok};
use crate::{
    command::Asker,
    problem::{self, Problem, Result},
};

/// How long the app remembers which repos a person can see.
/// A person who loses access keeps it for this time at most.
const ACCESS: Millis = 10 * MINUTE;

#[derive(Debug, Serialize, Deserialize)]
struct Access {
    repos: HashSet<String>,
    at: Millis,
}

#[derive(Serialize)]
struct WithSync<'a> {
    #[serde(flatten)]
    answer: dashboard::Dashboard<'a>,
    sync: Value,
    notices: Vec<String>,
}

/// An issue link such as `https://github.com/owner/repo/issues/1` gives `owner/repo`.
fn repo_of_issue(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let mut parts = url.path_segments()?;
    Some(format!("{}/{}", parts.next()?, parts.next()?))
}

impl AccountData {
    /// The repos that GitHub shows to this person.
    pub(super) async fn visible_repos(&self, engine: &Arc<Engine>, asker: &Asker) -> Result<HashSet<String>> {
        let key = format!("{ACCESS_KEYS}{}", asker.user);
        let (known, owner) = {
            let store = engine.store();
            (store.docs.get::<Access>(&key), store.docs.get::<Owner>(OWNER))
        };
        let now = now();
        if let Some(access) = known.filter(|access| access.at > now - ACCESS) {
            return Ok(access.repos);
        }
        let github = GitHub::default();
        github.set_token(&asker.token);
        let repos = match github.visible_repos(owner.ok_or_else(denied)?.installation).await {
            Ok(repos) => repos,
            // Remove the old answer, so a person without access cannot use it. Other errors go to the page.
            Err(Error::Refused { status: 401 | 403 | 404, .. }) => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        let access = Access { repos: repos.into_iter().collect(), at: now };
        if access.repos.is_empty() {
            engine.store().docs.remove(&key);
            self.save(engine)?;
            return Err(denied());
        }
        engine.store().docs.set(&key, &access);
        self.save(engine)?;
        Ok(access.repos)
    }
}

/// The page still works without a saved value that is not readable. It shows the notice.
fn or_notice<T: Default>(saved: StdResult<T, ReadError>, kind: Kind, text: &str, notices: &mut Vec<String>) -> T {
    saved.unwrap_or_else(|error| {
        notices.push(problem::log(kind, error.to_string()).tell(text));
        T::default()
    })
}

/// The answer for the page. Everything in it comes from the repos in `visible`.
pub(super) fn dashboard(
    engine: &Arc<Engine>,
    asker: &Asker,
    query: &Query,
    visible: &HashSet<String>,
) -> Result<Answer> {
    let now = now();
    let request =
        dashboard::Request::read(query, now).map_err(|e| Problem::refused(StatusCode::BAD_REQUEST, e.to_string()))?;
    let sync = status(engine, now);
    let mut notices = Vec::new();
    let mut answer = {
        let store = engine.store();
        let mut data = store.read(request.prs_since(), |repo| visible.contains(repo));
        // A pull request can close an issue of a repo that this person cannot see.
        data.issue_links.retain(|link| repo_of_issue(&link.url).is_some_and(|repo| visible.contains(&repo)));
        let owner = asker.user.to_string();
        data.areas = or_notice(store.try_areas(&owner), Kind::AreasNotReadable, AREAS_NOT_READABLE, &mut notices);
        data.limits = or_notice(store.limits(&owner), Kind::LimitsNotReadable, LIMITS_NOT_READABLE, &mut notices);
        data.quota_samples = store.quota_samples(request.samples_since(now), now);
        let answer = build_dashboard(&data, &request, now);
        if query.path.is_none() {
            return ok(&WithSync { answer, sync, notices });
        }
        serde_json::to_value(answer)?
    };
    answer["sync"] = sync;
    let path = query.path.as_deref().unwrap_or_default();
    match read_path(&answer, path) {
        value if !notices.is_empty() => ok(&json!({ "path": path, "value": value, "notices": notices })),
        Some(value) => ok(&json!({ "path": path, "value": value })),
        None => Err(Problem::refused(StatusCode::NOT_FOUND, format!("Nothing at {path}"))),
    }
}

fn status(engine: &Engine, now: Millis) -> Value {
    let state = engine.state();
    let schedule: Schedule = engine.store().docs.get(SCHEDULE).unwrap_or_default();
    // A short wait, for example after one failed request, is not worth a message.
    let paused_until = schedule.paused_until.filter(|until| *until > now + HOUR / 12);
    json!({
        "running": state.stepped_at.is_none() || schedule.has_more,
        "checkedAt": state.stepped_at,
        "nextAt": schedule.next_at,
        "pausedUntil": paused_until,
        "quotas": state.quotas,
        "way": "graphql",
    })
}
