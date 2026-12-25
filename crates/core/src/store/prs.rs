//! What GitHub tells about pull requests.

use crate::Millis;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PrName {
    pub repo: String,
    pub number: u32,
}

/// The review decision in an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Review {
    /// The REST API does not have it. The store then keeps the old value.
    NotTold,
    Decision(Option<String>),
}

/// A pull request in a list from GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub number: u32,
    pub title: String,
    pub url: String,
    pub author: String,
    pub is_draft: bool,
    pub review: Review,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub merged_at: Option<Millis>,
    pub closed_at: Option<Millis>,
}

/// The states that can change without a new update time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspection {
    pub name: PrName,
    pub is_draft: bool,
    pub review_decision: Option<String>,
    pub ci: Option<String>,
    pub mergeable: Option<String>,
    pub inspected_at: Millis,
}
