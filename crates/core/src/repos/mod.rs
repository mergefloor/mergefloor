//! The tracked repos, and the filter that chooses some of them.

mod areas;

pub use areas::{Area, AreaFinder, MAX_AREAS, OTHER, read_areas, with_topic_areas};

use serde::{Deserialize, Serialize};
use wildmatch::WildMatchPattern;

use crate::Millis;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackedRepo {
    pub name: String,
    /// The newest update that a complete sync has seen. None before the first sync.
    pub watermark: Option<Millis>,
    pub synced_at: Option<Millis>,
    pub error: Option<String>,
    /// The GitHub topics of the repo.
    pub topics: Vec<String>,
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// `owner/name`, where the name can contain `*`. The owner cannot, so a pattern never tracks all owners.
#[must_use]
pub fn is_trackable(text: &str) -> bool {
    text.split_once('/').is_some_and(|(owner, name)| {
        !owner.is_empty()
            && !name.is_empty()
            && owner.chars().all(is_name_char)
            && name.chars().all(|c| is_name_char(c) || c == '*')
    })
}

#[must_use]
pub fn is_pattern(text: &str) -> bool {
    text.contains('*')
}

/// Only `*` has a special meaning. No repo name can hold the second character.
type Glob = WildMatchPattern<'*', '\0'>;

/// A `*` never matches a `/`, so each part between two `/` has its own test. Letter case has no meaning on GitHub.
fn matches_name(pattern: &str, repo: &str) -> bool {
    let (pattern, repo) = (pattern.to_lowercase(), repo.to_lowercase());
    let (pattern, repo): (Vec<_>, Vec<_>) = (pattern.split('/').collect(), repo.split('/').collect());
    pattern.len() == repo.len() && pattern.iter().zip(repo).all(|(p, r)| Glob::new(p).matches(r))
}

/// The parts of a list with commas between them.
fn split_list(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').map(str::trim).filter(|part| !part.is_empty())
}

enum Test {
    Area(String),
    Name(String),
    Part(String),
}

/// A test from a comma-separated filter. A repo passes when one part matches: `my-org/*` is a pattern,
/// `owner/repo` is an exact name, `web` is a part of a name, and `area:Coding` is all repos of an area.
pub struct RepoFilter(Vec<Test>);

impl RepoFilter {
    #[must_use]
    pub fn new(filter: &str) -> Self {
        const AREA: &str = "area:";
        Self(
            split_list(filter)
                .map(|part| {
                    let lower = part.to_lowercase();
                    if let Some(area) = lower.strip_prefix(AREA) {
                        Test::Area(area.trim().into())
                    } else if is_pattern(part) || part.contains('/') {
                        Test::Name(lower)
                    } else {
                        Test::Part(lower)
                    }
                })
                .collect(),
        )
    }

    /// `area` is the area of the repo.
    #[must_use]
    pub fn matches(&self, repo: &str, area: &str) -> bool {
        self.0.is_empty()
            || self.0.iter().any(|test| match test {
                Test::Area(name) => area.to_lowercase() == *name,
                Test::Name(pattern) => matches_name(pattern, repo),
                Test::Part(part) => repo.to_lowercase().contains(part),
            })
    }
}
