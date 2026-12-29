//! Makes the full answer for the page from plain data.

mod factory;
mod focus;
mod lead;
mod pace;
mod tape;
mod trends;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{
    Millis,
    error::RequestError,
    pull_request::{IssueLink, PullRequest, TrackedPullRequest},
    quota::{LOOK_BACK, QuotaPoint, QuotaSample, Way, quota_graph, runs_out_at},
    repos::{Area, AreaFinder, OTHER, RepoFilter, TrackedRepo, with_topic_areas},
    span::{DAY, Span, SpanQuery},
    store::limits::Limits,
};

const MAX_OPEN_ROWS: usize = 1000;
const TAPE_ROWS: usize = 60;
const DEFAULT_STALE_DAYS: f64 = 3.0;
/// The last merge of a repo can be before a short span, so read at least this much.
const LEAST_READ: Millis = 60 * DAY;

/// The fields that the page or an agent sends.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Query {
    pub window: Option<String>,
    pub last: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub stale: Option<String>,
    pub filter: Option<String>,
    /// An agent can ask for one value, so it does not have to read the full answer.
    pub path: Option<String>,
}

/// A checked request of the page.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub span: Span,
    pub stale_days: f64,
    pub filter: String,
}

impl Request {
    /// # Errors
    ///
    /// A [`RequestError`] with a text for the person when a field is not valid.
    pub fn read(query: &Query, now: Millis) -> Result<Self, RequestError> {
        let span = SpanQuery {
            window: query.window.as_deref(),
            last: query.last.as_deref(),
            from: query.from.as_deref(),
            to: query.to.as_deref(),
        };
        let span = Span::read(span, now)?;
        let stale_days = match &query.stale {
            Some(text) => text
                .trim()
                .parse()
                .ok()
                .filter(|days: &f64| days.is_finite() && *days > 0.0)
                .ok_or(RequestError::Stale)?,
            None => DEFAULT_STALE_DAYS,
        };
        Ok(Self { span, stale_days, filter: query.filter.clone().unwrap_or_default() })
    }

    /// The start of the PR data that the request needs: the span, the span before it, and the last merges.
    #[must_use]
    pub fn prs_since(&self) -> Millis {
        self.span.previous_start().min(self.span.end - LEAST_READ)
    }

    /// The start of the quota samples that the request needs: the span, and the last minutes for the forecast.
    #[must_use]
    pub fn samples_since(&self, now: Millis) -> Millis {
        self.span.start.min(now - LOOK_BACK)
    }
}

/// All data that the page needs. Read it from `prs_since` and `samples_since`:
/// older or newer data changes the answer.
#[derive(Debug, Default)]
pub struct DashboardData<'a> {
    pub repos: Vec<&'a TrackedRepo>,
    pub patterns: Vec<String>,
    pub areas: Vec<Area>,
    pub limits: Limits,
    pub prs: Vec<&'a TrackedPullRequest>,
    /// The links of all repos and all times, because an issue counts at its first merge.
    pub issue_links: Vec<&'a IssueLink>,
    pub quota_samples: Vec<QuotaSample>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard<'a> {
    now: Millis,
    quota: QuotaReport,
    span: &'a Span,
    history_loads: usize,
    patterns: &'a [String],
    tracked: Vec<&'a str>,
    line: Vec<pace::PacePoint>,
    tape: Vec<tape::Event<'a>>,
    total: pace::Summary,
    repos: Vec<RepoReport<'a>>,
    areas: &'a [Area],
    limits: &'a Limits,
    no_area: Vec<&'a str>,
    topic_areas: Vec<String>,
    trends: trends::Trends,
    focus: focus::Focus,
    lead: lead::LeadTimes<'a>,
    factory: factory::Factory<'a>,
    open: Vec<&'a PullRequest>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct QuotaReport {
    points: Vec<QuotaPoint>,
    runs_out_at: RunsOutAt,
}

#[derive(Debug, Serialize)]
struct RunsOutAt {
    graphql: Option<f64>,
    rest: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RepoReport<'a> {
    name: &'a str,
    synced_at: Option<Millis>,
    error: Option<&'a str>,
    #[serde(flatten)]
    summary: pace::Summary,
}

impl QuotaReport {
    fn new(samples: &[QuotaSample], span: &Span, now: Millis) -> Self {
        let recent: Vec<_> = samples.iter().filter(|s| s.at > now - LOOK_BACK && s.at <= now).copied().collect();
        let runs_out_at =
            RunsOutAt { graphql: runs_out_at(&recent, Way::GraphQl, now), rest: runs_out_at(&recent, Way::Rest, now) };
        Self { points: quota_graph(samples, span), runs_out_at }
    }
}

#[must_use]
pub fn build_dashboard<'a>(data: &'a DashboardData<'a>, request: &'a Request, now: Millis) -> Dashboard<'a> {
    let Request { span, stale_days, filter } = request;
    let all_areas = with_topic_areas(&data.areas, &data.repos);
    let areas = AreaFinder::new(&all_areas, &data.repos);
    let filter = RepoFilter::new(filter);
    let repos: Vec<_> =
        data.repos.iter().copied().filter(|r| filter.matches(&r.name, areas.area_of(&r.name))).collect();

    let mut by_repo: HashMap<&str, Vec<&TrackedPullRequest>> = HashMap::new();
    for &pr in &data.prs {
        by_repo.entry(&pr.pr.repo).or_default().push(pr);
    }
    let prs_of = |repo: &TrackedRepo| by_repo.get(repo.name.as_str()).map(Vec::as_slice).unwrap_or_default();
    let prs: Vec<_> = repos.iter().flat_map(|r| prs_of(r)).copied().collect();
    let mut open: Vec<_> = prs.iter().map(|p| &p.pr).filter(|p| p.closed_at.is_none()).collect();
    open.sort_by_key(|p| p.updated_at);
    let factory = factory::Factory::new(&open, now);
    open.truncate(MAX_OPEN_ROWS);

    Dashboard {
        now,
        quota: QuotaReport::new(&data.quota_samples, span, now),
        span,
        history_loads: data.repos.iter().filter(|r| r.watermark.is_none() && r.synced_at.is_some()).count(),
        patterns: &data.patterns,
        tracked: data.repos.iter().map(|r| r.name.as_str()).collect(),
        line: pace::pace_line(&prs, span),
        tape: tape::tape(&prs, span.end, TAPE_ROWS),
        total: pace::Summary::new(&prs, span, *stale_days),
        repos: repos
            .iter()
            .map(|repo| RepoReport {
                name: &repo.name,
                synced_at: repo.synced_at,
                error: repo.error.as_deref(),
                summary: pace::Summary::new(prs_of(repo), span, *stale_days),
            })
            .collect(),
        areas: &data.areas,
        limits: &data.limits,
        no_area: data.repos.iter().map(|r| r.name.as_str()).filter(|r| areas.area_of(r) == OTHER).collect(),
        topic_areas: all_areas[data.areas.len()..].iter().map(|a| a.name.clone()).collect(),
        trends: trends::Trends::new(&prs, span, *stale_days),
        focus: focus::Focus::new(&prs, &repos, &all_areas, &areas, span),
        lead: lead::LeadTimes::new(&prs, &repos, &data.issue_links, span),
        factory,
        open,
    }
}
