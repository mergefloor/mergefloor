//! The REST way to read GitHub. The app uses it when the GraphQL quota is low.

use std::collections::HashMap;

use futures_util::{StreamExt, TryStreamExt, stream};
use jiff::Timestamp;
use mergefloor_core::{
    Millis,
    quota::{Quota, Quotas, Way},
    store::{Fetched, Review},
};
use reqwest::{StatusCode, header};
use serde::{Deserialize, de::DeserializeOwned};

use crate::{AvailableRepo, Error, GitHub, Result, graphql::message_of, now, usage::number};

const PAGE: usize = 100;
const PARALLEL: usize = 8;

#[derive(Debug, Deserialize)]
struct Login {
    login: String,
}

#[derive(Debug, Deserialize)]
struct RestPr {
    number: u32,
    title: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    user: Option<Login>,
    created_at: Timestamp,
    updated_at: Timestamp,
    merged_at: Option<Timestamp>,
    closed_at: Option<Timestamp>,
}

#[derive(Debug, Deserialize)]
struct RestRepo {
    full_name: String,
    private: bool,
    fork: bool,
    archived: bool,
    pushed_at: Option<String>,
    #[serde(default)]
    topics: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RestQuota {
    limit: u32,
    remaining: u32,
    reset: Millis,
}

#[derive(Debug, Deserialize)]
struct Resources {
    graphql: RestQuota,
    core: RestQuota,
}

#[derive(Debug, Deserialize)]
struct RateLimits {
    resources: Resources,
}

impl From<RestQuota> for Quota {
    fn from(quota: RestQuota) -> Self {
        Self { limit: quota.limit, remaining: quota.remaining, reset_at: quota.reset * 1000 }
    }
}

impl From<RestPr> for Fetched {
    fn from(pr: RestPr) -> Self {
        Self {
            number: pr.number,
            title: pr.title,
            url: pr.html_url,
            author: pr.user.map_or("ghost".into(), |user| user.login),
            is_draft: pr.draft,
            review: Review::NotTold,
            created_at: pr.created_at.as_millisecond(),
            updated_at: pr.updated_at.as_millisecond(),
            merged_at: pr.merged_at.map(Timestamp::as_millisecond),
            closed_at: pr.closed_at.map(Timestamp::as_millisecond),
        }
    }
}

impl From<RestRepo> for AvailableRepo {
    fn from(repo: RestRepo) -> Self {
        Self {
            name: repo.full_name,
            is_private: repo.private,
            is_fork: repo.fork,
            pushed_at: repo.pushed_at,
            open: None,
            topics: repo.topics,
        }
    }
}

fn prs_path(repo: &str, open_only: bool, size: usize, page: usize) -> String {
    let state = if open_only { "open" } else { "all" };
    format!("/repos/{repo}/pulls?state={state}&sort=updated&direction=desc&per_page={size}&page={page}")
}

impl GitHub {
    /// Reads one path. With `keep`, the client remembers the answer, and GitHub does not count
    /// the next request when the answer did not change.
    async fn get<T: DeserializeOwned>(&self, path: &str, keep: bool) -> Result<T> {
        let old = if keep { self.kept().get(path).cloned() } else { None };
        let mut request = self.request(reqwest::Method::GET, path);
        if let Some((etag, _)) = &old {
            request = request.header(header::IF_NONE_MATCH, etag);
        }
        let response = request.send().await?;
        let (status, headers) = (response.status(), response.headers().clone());
        if status != StatusCode::NOT_MODIFIED {
            let mut usage = self.usage();
            usage.spend(Way::Rest, 1, now());
            // The first check of each repo has no old answer to compare. It occurs once, so it does not slow the checks.
            usage.total += u32::from(!keep || old.is_some());
        }
        if headers.get("x-ratelimit-resource").is_some_and(|name| name == "core")
            && let (Some(remaining), Some(reset)) =
                (number(&headers, "x-ratelimit-remaining"), number(&headers, "x-ratelimit-reset"))
        {
            self.usage().see_remaining(Way::Rest, u32::try_from(remaining).unwrap_or(0), reset * 1000, now());
        }
        if let (StatusCode::NOT_MODIFIED, Some((_, body))) = (status, &old) {
            return Ok(serde_json::from_str(body)?);
        }
        let body = response.text().await?;
        if !status.is_success() {
            return Err(self.usage().refused(Way::Rest, (status, &headers), message_of(&body), false, now()));
        }
        let value = serde_json::from_str(&body)?;
        if let Some(etag) = headers.get(header::ETAG).filter(|_| keep).and_then(|etag| etag.to_str().ok()) {
            self.kept().insert(path.into(), (etag.into(), body));
        }
        Ok(value)
    }

    /// Reads all pages of a list in an answer such as `{ "repositories": [...] }`, or in a plain list.
    pub(crate) async fn pages<P: DeserializeOwned, T>(
        &self,
        path: &str,
        items: impl Fn(P) -> Vec<T>,
    ) -> Result<Vec<T>> {
        let mut found = Vec::new();
        for page in 1.. {
            let separator = if path.contains('?') { '&' } else { '?' };
            let answer = items(self.get(&format!("{path}{separator}per_page={PAGE}&page={page}"), false).await?);
            let is_last = answer.len() < PAGE;
            found.extend(answer);
            if is_last {
                break;
            }
        }
        Ok(found)
    }

    /// Reads the quotas of the account, for all tools. This request is free.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn quotas(&self) -> Result<Quotas> {
        let response = self.request(reqwest::Method::GET, "/rate_limit").send().await?;
        let (status, headers) = (response.status(), response.headers().clone());
        let body = response.text().await?;
        let mut usage = self.usage();
        if !status.is_success() {
            return Err(usage.refused(Way::Rest, (status, &headers), message_of(&body), false, now()));
        }
        let RateLimits { resources } = serde_json::from_str(&body)?;
        let quotas = Quotas { graphql: resources.graphql.into(), rest: resources.core.into() };
        usage.see(Way::GraphQl, quotas.graphql);
        usage.see(Way::Rest, quotas.rest);
        Ok(usage.quotas(now()).unwrap_or(quotas))
    }

    pub(crate) async fn rest_page(
        &self,
        repo: &str,
        open_only: bool,
        page: usize,
    ) -> Result<(Vec<Fetched>, Option<usize>)> {
        let prs: Vec<RestPr> = self.get(&prs_path(repo, open_only, PAGE, page), false).await?;
        let next = (prs.len() == PAGE).then_some(page + 1);
        Ok((prs.into_iter().map(Fetched::from).collect(), next))
    }

    pub(crate) async fn rest_updates(&self, repos: &[String]) -> Result<HashMap<String, Option<Millis>>> {
        let update = |repo: String| async move {
            match self.get::<Vec<RestPr>>(&prs_path(&repo, false, 1, 1), true).await {
                Ok(prs) => Ok(Some((repo, prs.first().map(|pr| pr.updated_at.as_millisecond())))),
                // A repo that GitHub refuses is not in the answer. All other errors stop the check.
                Err(Error::Refused { status: 404 | 451, .. }) => Ok(None),
                Err(error) => Err(error),
            }
        };
        let answers = stream::iter(repos.to_vec()).map(update).buffer_unordered(PARALLEL);
        answers.try_filter_map(async |found| Ok(found)).try_collect().await
    }

    pub(crate) async fn rest_name(&self, repo: &str) -> Result<String> {
        Ok(self.get::<RestRepo>(&format!("/repos/{repo}"), false).await?.full_name)
    }

    pub(crate) async fn rest_repos(&self) -> Result<Vec<AvailableRepo>> {
        let path = "/user/repos?affiliation=owner,collaborator,organization_member&sort=pushed";
        let repos = self.pages(path, |repos: Vec<RestRepo>| repos).await?;
        Ok(repos.into_iter().filter(|repo| !repo.archived).map(AvailableRepo::from).collect())
    }

    pub(crate) async fn rest_installed_repos(&self) -> Result<Vec<AvailableRepo>> {
        #[derive(Deserialize)]
        struct Installed {
            repositories: Vec<RestRepo>,
        }
        let repos = self.pages("/installation/repositories", |answer: Installed| answer.repositories).await?;
        Ok(repos.into_iter().filter(|repo| !repo.archived).map(AvailableRepo::from).collect())
    }
}
