//! The GraphQL way to read GitHub. One point reads 100 repos or 100 pull requests.

mod nodes;

use std::collections::{BTreeMap, HashMap};

use jiff::Timestamp;
use mergefloor_core::{
    Millis,
    pull_request::IssueLink,
    quota::Way,
    store::{Fetched, Inspection, PrName},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use crate::{AvailableRepo, Error, GitHub, Result, now};
use nodes::{
    CommitNode, InspectNode, IssueNode, IssuesNode, Named, PageInfo, PrNode, RateLimit, RepositoryAnswer, TimelineItem,
    TimelineNode, Updated, Viewer, WithPrs,
};

const PRS: &str = "query($owner:String!,$name:String!,$cursor:String,$states:[PullRequestState!]) {
  rateLimit { cost remaining resetAt }
  repository(owner:$owner,name:$name) {
    pullRequests(first:100,after:$cursor,states:$states,orderBy:{field:UPDATED_AT,direction:DESC}) {
      pageInfo { hasNextPage endCursor }
      nodes { number title url isDraft reviewDecision createdAt updatedAt mergedAt closedAt author { login } }
    }
  }
}";
const NAME: &str = "query($owner:String!,$name:String!) {
  rateLimit { cost remaining resetAt }
  repository(owner:$owner,name:$name) { nameWithOwner }
}";
const REPOS: &str = "query($cursor:String) {
  rateLimit { cost remaining resetAt }
  viewer {
    repositories(first:100,after:$cursor,isArchived:false,orderBy:{field:PUSHED_AT,direction:DESC},
      affiliations:[OWNER,COLLABORATOR,ORGANIZATION_MEMBER],
      ownerAffiliations:[OWNER,COLLABORATOR,ORGANIZATION_MEMBER]) {
      pageInfo { hasNextPage endCursor }
      nodes {
        nameWithOwner isPrivate isFork pushedAt pullRequests(states:OPEN) { totalCount }
        repositoryTopics(first:20) { nodes { topic { name } } }
      }
    }
  }
}";
const UPDATES: &str = "pullRequests(first:1,orderBy:{field:UPDATED_AT,direction:DESC}) { nodes { updatedAt } }";
const INSPECT: &str =
    "isDraft reviewDecision mergeable commits(last:1) { nodes { commit { statusCheckRollup { state } } } }";
const ISSUES: &str = "closingIssuesReferences(first:10) { nodes { url number title createdAt } }";
const TIMELINE: &str = "timelineItems(last:100) { nodes {
  ... on Comment { createdAt } ... on PullRequestCommit { commit { committedDate } }
  ... on HeadRefForcePushedEvent { createdAt } ... on ReadyForReviewEvent { createdAt }
  ... on ConvertToDraftEvent { createdAt } ... on LabeledEvent { createdAt } ... on ReopenedEvent { createdAt }
  ... on ReviewRequestedEvent { createdAt } ... on RenamedTitleEvent { createdAt }
  ... on BaseRefChangedEvent { createdAt }
} }";

/// How many items one request can ask for.
pub const UPDATES_BATCH: usize = 100;
pub const INSPECT_BATCH: usize = 50;
pub const ISSUES_BATCH: usize = 100;
pub const TIMELINE_BATCH: usize = 20;

#[derive(Debug, Deserialize)]
struct QueryError {
    #[serde(rename = "type")]
    kind: Option<String>,
    message: String,
}

#[derive(Debug, Deserialize)]
struct Answer {
    data: Option<Map<String, Value>>,
    #[serde(default)]
    errors: Vec<QueryError>,
}

fn split(repo: &str) -> (&str, &str) {
    repo.split_once('/').unwrap_or((repo, ""))
}

fn repo_field(position: usize, repo: &str, body: &str) -> String {
    let (owner, name) = split(repo);
    format!("r{position}: repository(owner:{},name:{}) {{ {body} }}", json!(owner), json!(name))
}

impl GitHub {
    /// Runs a query. A query of many repos can give errors for some, and still hold the others.
    async fn query(&self, text: &str, variables: Value) -> Result<(Map<String, Value>, Vec<QueryError>)> {
        let request = self.post("/graphql").json(&json!({ "query": text, "variables": variables }));
        let response = request.send().await?;
        let (status, headers) = (response.status(), response.headers().clone());
        let body = response.text().await?;
        let mut usage = self.usage();
        if !status.is_success() {
            return Err(usage.refused(Way::GraphQl, (status, &headers), message_of(&body), false, now()));
        }
        let Answer { data, errors } = serde_json::from_str(&body)?;
        let limit = data.as_ref().and_then(|data| RateLimit::deserialize(data.get("rateLimit")?).ok());
        if let Some(limit) = limit {
            usage.see_remaining(Way::GraphQl, limit.remaining, limit.reset_at.as_millisecond(), now());
            usage.spend(Way::GraphQl, limit.cost, now());
            usage.total += limit.cost;
        }
        let is_limit = errors.iter().any(|e| matches!(e.kind.as_deref(), Some("RATE_LIMITED" | "RATE_LIMIT")));
        match data {
            Some(data) if !is_limit => Ok((data, errors)),
            _ => {
                let message = errors.into_iter().next().map_or("no data".into(), |e| e.message);
                Err(usage.refused(Way::GraphQl, (status, &headers), message, is_limit, now()))
            }
        }
    }

    /// Runs a query for one thing. Any error stops it.
    async fn query_one<T: DeserializeOwned>(&self, text: &str, variables: Value) -> Result<T> {
        let (data, errors) = self.query(text, variables).await?;
        match errors.into_iter().next() {
            Some(error) => Err(Error::Query(error.message)),
            None => Ok(serde_json::from_value(Value::Object(data))?),
        }
    }

    /// Asks the same about many repos. A repo that GitHub refuses is null in the answer.
    async fn query_repos(&self, fields: &[String]) -> Result<Map<String, Value>> {
        let text = format!("{{ rateLimit {{ cost remaining resetAt }} {} }}", fields.join("\n"));
        Ok(self.query(&text, json!({})).await?.0)
    }

    pub(crate) async fn graphql_page(
        &self,
        repo: &str,
        open_only: bool,
        cursor: Option<&str>,
    ) -> Result<(Vec<Fetched>, Option<String>)> {
        let (owner, name) = split(repo);
        let states = open_only.then_some(["OPEN"]);
        let variables = json!({ "owner": owner, "name": name, "cursor": cursor, "states": states });
        let answer: RepositoryAnswer<WithPrs<PrNode>> = self.query_one(PRS, variables).await?;
        let mut list = answer.repository.ok_or_else(|| Error::Query("no such repo".into()))?.pull_requests;
        let next = list.page_info.take().and_then(PageInfo::next);
        Ok((list.present().map(Fetched::from).collect(), next))
    }

    pub(crate) async fn graphql_updates(&self, repos: &[String]) -> Result<HashMap<String, Option<Millis>>> {
        let mut found = HashMap::new();
        for batch in repos.chunks(UPDATES_BATCH) {
            let fields: Vec<_> = batch.iter().enumerate().map(|(i, repo)| repo_field(i, repo, UPDATES)).collect();
            let mut data = self.query_repos(&fields).await?;
            for (i, repo) in batch.iter().enumerate() {
                let answer = data.remove(&format!("r{i}")).unwrap_or_default();
                if let Some(answer) = serde_json::from_value::<Option<WithPrs<Updated>>>(answer)? {
                    let newest = answer.pull_requests.present().next().map(|pr| pr.updated_at.as_millisecond());
                    found.insert(repo.clone(), newest);
                }
            }
        }
        Ok(found)
    }

    pub(crate) async fn graphql_name(&self, repo: &str) -> Result<String> {
        let (owner, name) = split(repo);
        let answer: RepositoryAnswer<Named> = self.query_one(NAME, json!({ "owner": owner, "name": name })).await?;
        Ok(answer.repository.ok_or_else(|| Error::Query("no such repo".into()))?.name_with_owner)
    }

    pub(crate) async fn graphql_repos(&self) -> Result<Vec<AvailableRepo>> {
        let mut found = Vec::new();
        let mut cursor = None;
        loop {
            let answer: Viewer = self.query_one(REPOS, json!({ "cursor": cursor })).await?;
            let mut list = answer.viewer.repositories;
            cursor = list.page_info.take().and_then(PageInfo::next);
            found.extend(list.present().map(|node| AvailableRepo {
                name: node.name_with_owner,
                is_private: node.is_private,
                is_fork: node.is_fork,
                pushed_at: node.pushed_at,
                open: Some(node.pull_requests.total_count),
                topics: node.repository_topics.present().map(|t| t.topic.name).collect(),
            }));
            if cursor.is_none() {
                return Ok(found);
            }
        }
    }

    /// Reads the same fields of many pull requests. One that GitHub refuses is not in the answer.
    async fn read_prs<T: DeserializeOwned>(
        &self,
        prs: &[PrName],
        batch: usize,
        body: &str,
    ) -> Result<Vec<(PrName, T)>> {
        let mut found = Vec::new();
        for prs in prs.chunks(batch) {
            let mut by_repo: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
            for pr in prs {
                by_repo.entry(&pr.repo).or_default().push(pr.number);
            }
            let fields: Vec<_> = by_repo
                .iter()
                .enumerate()
                .map(|(i, (repo, numbers))| {
                    let prs: Vec<_> =
                        numbers.iter().map(|n| format!("p{n}: pullRequest(number:{n}) {{ {body} }}")).collect();
                    repo_field(i, repo, &prs.join(" "))
                })
                .collect();
            let mut data = self.query_repos(&fields).await?;
            for (i, (repo, numbers)) in by_repo.into_iter().enumerate() {
                let mut answer = data.remove(&format!("r{i}")).unwrap_or_default();
                for number in numbers {
                    let node = answer.get_mut(format!("p{number}")).map(Value::take).unwrap_or_default();
                    if let Some(node) = serde_json::from_value::<Option<T>>(node)? {
                        found.push((PrName { repo: repo.into(), number }, node));
                    }
                }
            }
        }
        Ok(found)
    }

    /// Reads draft, review, CI and conflict states. A CI result does not change the update time of a pull request.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn inspect(&self, prs: &[PrName]) -> Result<Vec<Inspection>> {
        let found = self.read_prs::<InspectNode>(prs, INSPECT_BATCH, INSPECT).await?;
        let inspected_at = now();
        Ok(found
            .into_iter()
            .map(|(name, node)| Inspection {
                name,
                is_draft: node.is_draft,
                review_decision: node.review_decision,
                ci: node.commits.present().next().and_then(CommitNode::state),
                mergeable: node.mergeable,
                inspected_at,
            })
            .collect())
    }

    /// Reads the issues that each merged pull request closes. `merged_at` gives the time of each merge.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn issues(&self, prs: &[(PrName, Millis)]) -> Result<Vec<(PrName, Vec<IssueLink>)>> {
        let times: HashMap<_, _> = prs.iter().cloned().collect();
        let names: Vec<_> = prs.iter().map(|(name, _)| name.clone()).collect();
        let found = self.read_prs::<IssuesNode>(&names, ISSUES_BATCH, ISSUES).await?;
        let link = |name: &PrName, node: IssueNode| IssueLink {
            url: node.url,
            number: node.number,
            title: node.title,
            created_at: node.created_at.as_millisecond(),
            repo: name.repo.clone(),
            pr: name.number,
            merged_at: times[name],
        };
        Ok(found
            .into_iter()
            .map(|(name, node)| {
                let links = node.closing_issues_references.present().map(|issue| link(&name, issue)).collect();
                (name, links)
            })
            .collect())
    }

    /// Reads when each pull request had activity.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn timelines(&self, prs: &[PrName]) -> Result<Vec<(PrName, Vec<Millis>)>> {
        let found = self.read_prs::<TimelineNode>(prs, TIMELINE_BATCH, TIMELINE).await?;
        let times = |node: TimelineNode| {
            node.timeline_items.present().filter_map(TimelineItem::time).map(Timestamp::as_millisecond).collect()
        };
        Ok(found.into_iter().map(|(name, node)| (name, times(node))).collect())
    }
}

/// The text in a refused answer.
pub fn message_of(body: &str) -> String {
    let message = serde_json::from_str::<Value>(body).ok().and_then(|body| Some(body["message"].as_str()?.to_owned()));
    message.unwrap_or_else(|| "no reason given".into())
}
