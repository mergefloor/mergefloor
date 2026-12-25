//! Areas put repos in groups, such as Coding and Docs. They come from rules of the person and from GitHub topics.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AreaError;

use super::{TrackedRepo, is_pattern, is_trackable, matches_name, split_list};

/// The name for repos that are in no area.
pub const OTHER: &str = "Other";
/// More areas than colors make the chart hard to read.
pub const MAX_AREAS: usize = 7;
const MAX_NAME: usize = 40;
/// One area can hold many patterns, but not so many that its row is too big for a database.
const MAX_PATTERNS: usize = 50;
const MAX_PATTERN_LENGTH: usize = 100;
const TOPIC: &str = "topic:";
/// A repo topic such as `focus-social` puts the repo in the area Social, and makes the area when it is new.
const FOCUS_TOPIC: &str = "focus-";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    pub name: String,
    /// Comma-separated repo names, patterns, and `topic:name` rules.
    pub patterns: String,
    /// The color of the area. It stays the same when other areas change.
    pub slot: usize,
}

fn is_topic_rule(text: &str) -> bool {
    text.strip_prefix(TOPIC).is_some_and(|topic| {
        !topic.starts_with('-') && !topic.is_empty() && topic.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-'))
    })
}

/// Checks areas that a person sends.
///
/// # Errors
///
/// An [`AreaError`] with a text for the person when something is wrong.
pub fn read_areas(input: &Value) -> Result<Vec<Area>, AreaError> {
    let items = input.as_array().ok_or(AreaError::NoList)?;
    if items.len() > MAX_AREAS {
        return Err(AreaError::TooMany(MAX_AREAS));
    }
    let mut names = HashSet::from([OTHER.to_lowercase()]);
    let mut used = HashSet::new();
    let mut areas = Vec::new();
    for item in items {
        let name = item["name"].as_str().unwrap_or_default().trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.contains(',') {
            return Err(AreaError::Name(MAX_NAME));
        }
        if !names.insert(name.to_lowercase()) {
            return Err(AreaError::NameTaken(name.into()));
        }
        let patterns = read_patterns(name, item["patterns"].as_str().unwrap_or_default())?;
        let slot =
            item["slot"].as_u64().map(|slot| slot as usize).filter(|slot| *slot < MAX_AREAS && used.insert(*slot));
        areas.push((name, patterns, slot));
    }
    let mut free = (0..MAX_AREAS).filter(|slot| !used.contains(slot));
    Ok(areas
        .into_iter()
        .filter_map(|(name, patterns, slot)| {
            Some(Area { name: name.into(), patterns, slot: slot.or_else(|| free.next())? })
        })
        .collect())
}

fn read_patterns(area: &str, text: &str) -> Result<String, AreaError> {
    let area = area.to_owned();
    let parts: Vec<_> = split_list(text).collect();
    if parts.len() > MAX_PATTERNS || parts.iter().any(|p| p.chars().count() > MAX_PATTERN_LENGTH) {
        return Err(AreaError::TooManyPatterns { area, count: MAX_PATTERNS, length: MAX_PATTERN_LENGTH });
    }
    match parts.iter().find(|p| !is_trackable(p) && !is_topic_rule(p)) {
        Some(wrong) => Err(AreaError::WrongPattern { area, pattern: (*wrong).into() }),
        None if parts.is_empty() => Err(AreaError::NoPattern(area)),
        None => Ok(parts.join(", ")),
    }
}

/// `Docs and site` and the topic `docs-and-site` are the same area.
fn slug(name: &str) -> String {
    let mut slug = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug
}

fn title(topic: &str) -> String {
    let text = topic.replace('-', " ");
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Adds the areas that only GitHub topics name. They take the free colors in the order of their names.
#[must_use]
pub fn with_topic_areas(areas: &[Area], repos: &[&TrackedRepo]) -> Vec<Area> {
    let known: HashSet<_> = areas.iter().map(|a| slug(&a.name)).chain([slug(OTHER)]).collect();
    let found: BTreeSet<_> = repos
        .iter()
        .flat_map(|r| &r.topics)
        .filter_map(|t| t.strip_prefix(FOCUS_TOPIC))
        .filter(|t| !t.is_empty() && !known.contains(*t))
        .collect();
    let free = (0..MAX_AREAS).filter(|slot| !areas.iter().any(|a| a.slot == *slot));
    let extra =
        found.into_iter().zip(free).map(|(topic, slot)| Area { name: title(topic), patterns: String::new(), slot });
    areas.iter().cloned().chain(extra).collect()
}

enum Rule<'a> {
    Exact(&'a str),
    Topic(&'a str),
    /// A pattern with the count of its fixed characters.
    Pattern(&'a str, usize),
}

impl Rule<'_> {
    /// A higher value goes first.
    fn exactness(&self) -> (u8, usize) {
        match self {
            Self::Exact(_) => (2, 0),
            Self::Topic(_) => (1, 0),
            Self::Pattern(_, fixed) => (0, *fixed),
        }
    }
}

/// Finds the area of a repo. The first rule that matches wins: a `focus-` topic, the exact repo name,
/// `topic:x`, then patterns from the most exact to the least exact.
pub struct AreaFinder<'a> {
    topics: HashMap<&'a str, &'a [String]>,
    by_slug: HashMap<String, &'a str>,
    rules: Vec<(&'a str, Rule<'a>)>,
}

impl<'a> AreaFinder<'a> {
    #[must_use]
    pub fn new(areas: &'a [Area], repos: &[&'a TrackedRepo]) -> Self {
        let mut rules: Vec<_> = areas
            .iter()
            .flat_map(|area| {
                split_list(&area.patterns).map(|part| {
                    let rule = match part.strip_prefix(TOPIC) {
                        Some(topic) => Rule::Topic(topic),
                        None if is_pattern(part) => Rule::Pattern(part, part.replace('*', "").len()),
                        None => Rule::Exact(part),
                    };
                    (area.name.as_str(), rule)
                })
            })
            .collect();
        rules.sort_by_key(|(_, rule)| std::cmp::Reverse(rule.exactness()));
        Self {
            topics: repos.iter().map(|r| (r.name.as_str(), r.topics.as_slice())).collect(),
            by_slug: areas.iter().map(|a| (slug(&a.name), a.name.as_str())).collect(),
            rules,
        }
    }

    #[must_use]
    pub fn area_of(&self, repo: &str) -> &'a str {
        let topics = self.topics.get(repo).copied().unwrap_or_default();
        let focus =
            topics.iter().filter(|t| t.strip_prefix(FOCUS_TOPIC).is_some_and(|t| self.by_slug.contains_key(t))).min();
        if let Some(topic) = focus {
            return self.by_slug[&topic[FOCUS_TOPIC.len()..]];
        }
        let matches = |rule: &Rule| match rule {
            Rule::Topic(topic) => topics.iter().any(|t| t == topic),
            Rule::Exact(name) | Rule::Pattern(name, _) => matches_name(name, repo),
        };
        self.rules.iter().find(|(_, rule)| matches(rule)).map_or(OTHER, |(area, _)| area)
    }
}
