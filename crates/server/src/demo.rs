//! Invented data, to see the page without GitHub. Each start shows the same team.

use std::f64::consts::TAU;

use fastrand::Rng;
use mergefloor_core::{
    Millis,
    pull_request::IssueLink,
    quota::{Quota, Quotas},
    span::{DAY, HOUR, MINUTE},
    store::{Fetched, Inspection, PrName, Review, Store},
};
use mergefloor_github::{Engine, GitHub, Pace, now};

const SEED: u64 = 7;
const DAYS: i64 = 75;
/// The team gets faster in the last days.
const FAST_DAYS: i64 = 21;
/// Each repo with its pull requests per day and its area.
const REPOS: [(&str, f64, &str); 7] = [
    ("acme/web", 9.0, "focus-product"),
    ("acme/api", 7.0, "focus-product"),
    ("acme/mobile", 4.0, "focus-product"),
    ("acme/ci-tools", 3.0, "focus-factory"),
    ("acme/infra", 2.5, "focus-factory"),
    ("acme/docs", 2.0, "focus-docs"),
    ("acme/marketing", 1.2, "focus-social"),
];
const VERBS: [&str; 7] = ["Add", "Fix", "Speed up", "Remove", "Test", "Move", "Simplify"];
const THINGS: [&str; 12] = [
    "the invoice export",
    "the login redirect",
    "the search index",
    "the retry of failed jobs",
    "the image cache",
    "the billing webhook",
    "the settings page",
    "the nightly build",
    "the empty state of the inbox",
    "the rate limit of the public API",
    "the release notes",
    "the onboarding email",
];
const PEOPLE: [&str; 6] = ["ada", "grace", "linus", "margaret", "agent-7", "agent-12"];

struct Team {
    rng: Rng,
    now: Millis,
}

/// What one repo did.
#[derive(Default)]
struct Work {
    prs: Vec<Fetched>,
    issues: Vec<(PrName, Vec<IssueLink>)>,
    inspections: Vec<Inspection>,
}

impl Team {
    fn pick(&mut self, list: &[&str]) -> String {
        list[self.rng.usize(..list.len())].into()
    }

    fn title(&mut self) -> String {
        format!("{} {}", self.pick(&VERBS), self.pick(&THINGS))
    }

    /// Most values are near `middle`, and some are much longer. Real waiting times look like this.
    fn wait(&mut self, middle: Millis, spread: f64) -> Millis {
        let normal = (-2.0 * (1.0 - self.rng.f64()).ln()).sqrt() * (TAU * self.rng.f64()).cos();
        (middle as f64 * (spread * normal).exp()) as Millis
    }

    fn part(&mut self, most: Millis) -> Millis {
        (self.rng.f64() * most as f64) as Millis
    }

    fn work(&mut self, repo: &str, per_day: f64) -> Work {
        let mut work = Work::default();
        for day in (0..DAYS).rev() {
            let is_weekend = day % 7 >= 5;
            let pace = if is_weekend { 0.2 } else { 1.0 } * if day < FAST_DAYS { 1.5 } else { 1.0 };
            let count = (per_day * pace * (0.6 + 0.8 * self.rng.f64())).round() as usize;
            for _ in 0..count {
                self.add_pr(&mut work, repo, day);
            }
        }
        work
    }

    fn add_pr(&mut self, work: &mut Work, repo: &str, day: i64) {
        let number = 101 + work.prs.len() as u32;
        let name = PrName { repo: repo.into(), number };
        let created_at = self.now - day * DAY - self.part(14 * HOUR);
        let ended_at = created_at + self.wait(3 * HOUR, 1.1).max(4 * MINUTE);
        // Old open pull requests are rare, because a team closes them at some time.
        let is_open = ended_at > self.now || self.rng.f64() < 0.22 * (-day as f64 / 5.0).exp();
        let is_merged = !is_open && self.rng.f64() < 0.92;
        let updated_at = if is_open {
            let last = self.now - self.part(HOUR);
            (created_at + self.wait(26 * HOUR, 1.1)).min(last).max(created_at)
        } else {
            ended_at
        };
        let is_draft = is_open && self.rng.f64() < 0.2;
        if is_open {
            work.inspections.push(self.inspection(name, is_draft));
        } else if is_merged && self.rng.f64() < 0.7 {
            let issue = IssueLink {
                url: format!("https://github.com/{repo}/issues/{}", number + 5000),
                number: number + 5000,
                title: self.title(),
                created_at: created_at - self.wait(20 * HOUR, 1.3),
                repo: repo.into(),
                pr: number,
                merged_at: ended_at,
            };
            work.issues.push((name, vec![issue]));
        }
        work.prs.push(Fetched {
            number,
            title: self.title(),
            url: format!("https://github.com/{repo}/pull/{number}"),
            author: self.pick(&PEOPLE),
            is_draft,
            review: Review::Decision(None),
            created_at,
            updated_at,
            merged_at: is_merged.then_some(ended_at),
            closed_at: (!is_open).then_some(ended_at),
        });
    }

    fn inspection(&mut self, name: PrName, is_draft: bool) -> Inspection {
        let place = self.rng.f64();
        let ci = if place < 0.26 {
            "FAILURE"
        } else if place < 0.36 {
            "PENDING"
        } else {
            "SUCCESS"
        };
        let review = if place < 0.44 {
            "CHANGES_REQUESTED"
        } else if place < 0.8 {
            "REVIEW_REQUIRED"
        } else {
            "APPROVED"
        };
        Inspection {
            name,
            is_draft,
            review_decision: Some(review.into()),
            ci: Some(ci.into()),
            mergeable: Some(if place < 0.14 { "CONFLICTING" } else { "MERGEABLE" }.into()),
            inspected_at: self.now,
        }
    }
}

/// An invented use of the quota. It grows to a different height in each hour, and then starts again.
fn quota(at: Millis, top: f64, shift: Millis) -> Quota {
    let at = at + shift;
    let part = (at % HOUR) as f64 / HOUR as f64;
    let height = 0.7 + 0.3 * (at as f64 / (5 * HOUR) as f64).sin();
    let remaining = (5000.0 * (1.0 - part * top * height)).round() as u32;
    Quota { limit: 5000, remaining, reset_at: at - shift + HOUR - at % HOUR }
}

fn store(now: Millis) -> Store {
    let mut store = Store::default();
    store.set_repos(REPOS.map(|(name, _, topic)| (name.into(), vec![topic.into()])));
    let mut team = Team { rng: Rng::with_seed(SEED), now };
    for (repo, per_day, _) in REPOS {
        let work = team.work(repo, per_day);
        store.save_prs(repo, work.prs, now);
        store.entries_mut().save_issues(&[], work.issues, now);
        store.entries_mut().save_inspections(work.inspections, now);
        store.change_repo(repo, |repo| repo.tracked.watermark = Some(now));
    }
    store.docs.set("patterns", &["acme/*"]);
    for at in (now - DAY..=now).step_by(2 * MINUTE as usize) {
        store.save_quotas(at, Quotas { graphql: quota(at, 0.45, 0), rest: quota(at, 0.8, 20 * MINUTE) });
    }
    store
}

/// No server is at this address, so the demo can never show real repos.
const NOWHERE: &str = "http://localhost:0";

/// An engine with the invented data.
pub fn engine() -> Engine {
    Engine::new(GitHub::new(NOWHERE), store(now()), Pace::SERVER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_has_work_at_all_places() {
        let store = store(now());
        let data = store.read(0, |_| true);
        assert_eq!(data.repos.len(), REPOS.len());
        let open = data.prs.iter().filter(|p| p.pr.closed_at.is_none()).count();
        assert!(data.prs.len() > 1000 && (20..200).contains(&open), "{} PRs, {open} open", data.prs.len());
        assert!(data.issue_links.len() > 500);
    }
}
