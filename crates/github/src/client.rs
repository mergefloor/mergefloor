//! The client for GitHub. It uses GraphQL, or REST when the GraphQL quota is low.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use mergefloor_core::{Millis, quota::Way, store::Fetched};
use reqwest::{Method, RequestBuilder, header};
use serde::Serialize;

use crate::{Result, Spent, now, usage::Usage};

const API: &str = "https://api.github.com";
const TIMEOUT: Duration = Duration::from_secs(30);
/// A cursor belongs to the API that made it. The ones of REST start like this.
const REST_CURSOR: &str = "rest:";

/// A repo that the account can read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableRepo {
    pub name: String,
    pub is_private: bool,
    pub is_fork: bool,
    pub pushed_at: Option<String>,
    /// The count of open pull requests. None when unknown.
    pub open: Option<u32>,
    pub topics: Vec<String>,
}

/// An answer that did not change is free. This holds the `ETag` and the body of each path.
type Kept = HashMap<String, (String, String)>;

#[derive(Debug)]
pub struct GitHub {
    http: reqwest::Client,
    api: String,
    token: Mutex<String>,
    usage: Mutex<Usage>,
    kept: Mutex<Kept>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // No code that holds a lock can stop in the middle of a change, so the value is always good.
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Default for GitHub {
    fn default() -> Self {
        Self::new(API)
    }
}

impl GitHub {
    /// A client for a GitHub server. The tests and GitHub Enterprise have another address.
    #[must_use]
    pub fn new(api: &str) -> Self {
        Self {
            http: reqwest::Client::new(),
            api: api.into(),
            token: Mutex::default(),
            usage: Mutex::default(),
            kept: Mutex::default(),
        }
    }

    /// Sets the token for the next requests. Each host has its own way to get one.
    pub fn set_token(&self, token: &str) {
        *lock(&self.token) = token.into();
    }

    pub(crate) fn usage(&self) -> MutexGuard<'_, Usage> {
        lock(&self.usage)
    }

    pub(crate) fn kept(&self) -> MutexGuard<'_, Kept> {
        lock(&self.kept)
    }

    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub(crate) fn api(&self) -> &str {
        &self.api
    }

    pub(crate) fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.api))
            .bearer_auth(lock(&self.token))
            .header(header::ACCEPT, "application/vnd.github+json")
            .header(header::USER_AGENT, "mergefloor")
            .timeout(TIMEOUT)
    }

    pub(crate) fn post(&self, path: &str) -> RequestBuilder {
        self.request(Method::POST, path)
    }

    /// The API that the next request uses. None when both quotas are low.
    pub fn way(&self) -> Option<Way> {
        self.usage().way(now())
    }

    /// The time when the first of the two quotas resets.
    pub fn resumes_at(&self) -> Millis {
        let now = now();
        self.usage().quotas(now).map_or(now, |quotas| quotas.graphql.reset_at.min(quotas.rest.reset_at))
    }

    /// The points that count against the hourly budget, since the start.
    pub fn spent(&self) -> u32 {
        self.usage().total
    }

    pub fn spent_last_hour(&self) -> Spent {
        self.usage().spent_last_hour(now())
    }

    fn uses_rest(&self) -> bool {
        self.way() == Some(Way::Rest)
    }

    /// Reads one page of pull requests, the newest update first. Gives the cursor of the next page.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn pr_page(
        &self,
        repo: &str,
        open_only: bool,
        cursor: Option<&str>,
    ) -> Result<(Vec<Fetched>, Option<String>)> {
        // A list ends on the API where it started.
        let page = match cursor {
            Some(cursor) => cursor.strip_prefix(REST_CURSOR).and_then(|page| page.parse().ok()),
            None => self.uses_rest().then_some(1),
        };
        match page {
            Some(page) => {
                let (prs, next) = self.rest_page(repo, open_only, page).await?;
                Ok((prs, next.map(|page| format!("{REST_CURSOR}{page}"))))
            }
            None => self.graphql_page(repo, open_only, cursor).await,
        }
    }

    /// The newest update of each repo. A repo without pull requests has None.
    /// A repo that GitHub refuses is not in the answer.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn last_updates(&self, repos: &[String]) -> Result<HashMap<String, Option<Millis>>> {
        if self.uses_rest() { self.rest_updates(repos).await } else { self.graphql_updates(repos).await }
    }

    /// The name of a repo as GitHub writes it.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request, for example because there is no such repo.
    pub async fn canonical_name(&self, repo: &str) -> Result<String> {
        if self.uses_rest() { self.rest_name(repo).await } else { self.graphql_name(repo).await }
    }

    /// All repos that the person can read.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn available_repos(&self) -> Result<Vec<AvailableRepo>> {
        if self.uses_rest() { self.rest_repos().await } else { self.graphql_repos().await }
    }
}
