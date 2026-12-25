//! The shapes of the GraphQL answers.

use jiff::Timestamp;
use mergefloor_core::store::{Fetched, Review};
use serde::Deserialize;

/// GitHub puts null in a list for an item that this app cannot read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct List<T> {
    nodes: Option<Vec<Option<T>>>,
    pub page_info: Option<PageInfo>,
}

impl<T> List<T> {
    pub fn present(self) -> impl Iterator<Item = T> {
        self.nodes.into_iter().flatten().flatten()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

impl PageInfo {
    pub fn next(self) -> Option<String> {
        self.end_cursor.filter(|_| self.has_next_page)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimit {
    pub cost: u32,
    pub remaining: u32,
    pub reset_at: Timestamp,
}

#[derive(Debug, Deserialize)]
struct Login {
    login: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrNode {
    number: u32,
    title: String,
    url: String,
    is_draft: bool,
    review_decision: Option<String>,
    created_at: Timestamp,
    updated_at: Timestamp,
    merged_at: Option<Timestamp>,
    closed_at: Option<Timestamp>,
    author: Option<Login>,
}

impl From<PrNode> for Fetched {
    fn from(node: PrNode) -> Self {
        Self {
            number: node.number,
            title: node.title,
            url: node.url,
            author: node.author.map_or("ghost".into(), |author| author.login),
            is_draft: node.is_draft,
            review: Review::Decision(node.review_decision),
            created_at: node.created_at.as_millisecond(),
            updated_at: node.updated_at.as_millisecond(),
            merged_at: node.merged_at.map(Timestamp::as_millisecond),
            closed_at: node.closed_at.map(Timestamp::as_millisecond),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct RepositoryAnswer<T> {
    pub repository: Option<T>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WithPrs<T> {
    pub pull_requests: List<T>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Updated {
    pub updated_at: Timestamp,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Named {
    pub name_with_owner: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssuesNode {
    pub closing_issues_references: List<IssueNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueNode {
    pub url: String,
    pub number: u32,
    pub title: String,
    pub created_at: Timestamp,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineNode {
    pub timeline_items: List<TimelineItem>,
}

/// A comment, an event or a commit. An item of another type has no time.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineItem {
    created_at: Option<Timestamp>,
    commit: Option<CommitTime>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitTime {
    committed_date: Timestamp,
}

impl TimelineItem {
    pub fn time(self) -> Option<Timestamp> {
        self.created_at.or(self.commit.map(|commit| commit.committed_date))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectNode {
    pub is_draft: bool,
    pub review_decision: Option<String>,
    pub mergeable: Option<String>,
    pub commits: List<CommitNode>,
}

#[derive(Debug, Deserialize)]
pub struct CommitNode {
    commit: Option<Checks>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Checks {
    status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
struct Rollup {
    state: String,
}

impl CommitNode {
    pub fn state(self) -> Option<String> {
        Some(self.commit?.status_check_rollup?.state)
    }
}

#[derive(Debug, Deserialize)]
pub struct Viewer {
    pub viewer: ViewerRepos,
}

#[derive(Debug, Deserialize)]
pub struct ViewerRepos {
    pub repositories: List<RepoNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoNode {
    pub name_with_owner: String,
    pub is_private: bool,
    pub is_fork: bool,
    pub pushed_at: Option<String>,
    pub pull_requests: Count,
    pub repository_topics: List<TopicNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Count {
    pub total_count: u32,
}

#[derive(Debug, Deserialize)]
pub struct TopicNode {
    pub topic: Topic,
}

#[derive(Debug, Deserialize)]
pub struct Topic {
    pub name: String,
}
