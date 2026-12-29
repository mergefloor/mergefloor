mod common;

use common::NOW;
use mergefloor_core::{
    Millis,
    pull_request::{IssueLink, Station},
    quota::{Quota, Quotas},
    span::{DAY, HOUR},
    store::{Fetched, Inspection, PrName, Review, Store, Write},
};

fn fetched(number: u32, updated_at: Millis) -> Fetched {
    Fetched {
        number,
        title: "t".into(),
        url: "u".into(),
        author: "x".into(),
        is_draft: false,
        review: Review::NotTold,
        created_at: NOW - 10 * DAY,
        updated_at,
        merged_at: None,
        closed_at: None,
    }
}

fn merged(number: u32, at: Millis) -> Fetched {
    Fetched { merged_at: Some(at), closed_at: Some(at), ..fetched(number, at) }
}

fn store(repos: &[&str]) -> Store {
    let mut store = Store::default();
    track(&mut store, repos);
    store
}

fn track(store: &mut Store, repos: &[&str]) {
    store.set_repos(repos.iter().map(|name| ((*name).into(), Vec::new())));
}

fn name(repo: &str, number: u32) -> PrName {
    PrName { repo: repo.into(), number }
}

fn inspection(number: u32, ci: &str, inspected_at: Millis) -> Inspection {
    Inspection {
        name: name("a/b", number),
        is_draft: false,
        review_decision: None,
        ci: Some(ci.into()),
        mergeable: Some("MERGEABLE".into()),
        inspected_at,
    }
}

/// Does what a host does: saves the writes in two tables, and loads a new store from them.
fn reload(writes: Vec<Write>) -> Store {
    let (mut docs, mut blocks) = (Vec::new(), Vec::new());
    for write in writes {
        match write {
            Write::PutDoc { key, body } => docs.push((key, body)),
            Write::PutBlock { body, .. } => blocks.push(body),
            Write::DeleteDoc { .. } | Write::DeleteBlocks { .. } => {}
        }
    }
    Store::load(docs, blocks).unwrap()
}

#[test]
fn a_new_store_from_the_saved_rows_gives_the_same_data() {
    let mut old = store(&["a/b"]);
    old.save_prs("a/b", vec![fetched(1, NOW), merged(300, NOW - DAY)], NOW);
    old.entries_mut().save_inspections(vec![inspection(1, "SUCCESS", NOW)], NOW);
    let mut new = reload(old.take_writes());
    let prs = |store: &Store| store.read(0, |_| true).prs.into_iter().cloned().collect::<Vec<_>>();
    assert_eq!(prs(&new).len(), 2);
    assert_eq!(prs(&new), prs(&old));
    assert!(new.take_writes().is_empty() && old.take_writes().is_empty());
}

#[test]
fn writes_that_were_not_saved_come_again_with_the_newest_values() {
    let mut store = store(&["a/b", "a/c"]);
    store.save_prs("a/b", vec![fetched(1, NOW)], NOW);
    store.save_prs("a/c", vec![fetched(1, NOW)], NOW);
    store.docs.set("gone", &1);
    store.take_writes();
    store.docs.remove("gone");
    store.save_prs("a/b", vec![fetched(2, NOW)], NOW);
    track(&mut store, &["a/b"]);
    let failed = store.take_writes();
    store.put_back(failed);
    // The repo comes back before the next save, so its old rows go first and its new rows stay.
    track(&mut store, &["a/b", "a/c"]);
    store.save_prs("a/c", vec![fetched(3, NOW)], NOW);
    let writes = store.take_writes();
    assert_eq!(writes[0], Write::DeleteBlocks { repo: "a/c".into() });
    assert!(writes.contains(&Write::DeleteDoc { key: "gone".into() }));
    let new = reload(writes);
    let mut numbers: Vec<_> = new.read(0, |_| true).prs.iter().map(|pr| pr.pr.number).collect();
    numbers.sort_unstable();
    assert_eq!(numbers, [1, 2, 3]);
    assert!(store.take_writes().is_empty());
}

#[test]
fn many_changes_make_few_writes() {
    let mut store = store(&["a/b"]);
    store.save_prs("a/b", (1..=500).map(|number| fetched(number, NOW)).collect(), NOW);
    let blocks = store.take_writes().into_iter().filter(|w| matches!(w, Write::PutBlock { .. })).count();
    assert_eq!(blocks, 2);
}

#[test]
fn an_inspection_that_finds_nothing_new_makes_no_write() {
    let mut store = store(&["a/b"]);
    store.save_prs("a/b", vec![fetched(1, NOW)], NOW);
    store.entries_mut().save_inspections(vec![inspection(1, "PENDING", NOW)], NOW);
    store.take_writes();
    store.entries_mut().save_inspections(vec![inspection(1, "PENDING", NOW + 1)], NOW + 1);
    assert!(store.take_writes().is_empty());
    store.entries_mut().save_inspections(vec![inspection(1, "SUCCESS", NOW + 2)], NOW + 2);
    assert_eq!(store.take_writes().len(), 1);
}

#[test]
fn the_wait_starts_at_the_last_activity_and_then_at_each_move() {
    let mut store = store(&["a/b"]);
    store.save_prs("a/b", vec![fetched(1, NOW - HOUR)], NOW);
    let place = |store: &Store| {
        let pr = &store.read(0, |_| true).prs[0].pr;
        (pr.station.unwrap(), pr.station_since.unwrap())
    };
    assert_eq!(place(&store), (Station::Unknown, NOW - HOUR));
    store.entries_mut().save_inspections(vec![inspection(1, "PENDING", NOW)], NOW);
    assert_eq!(place(&store), (Station::Ci, NOW - HOUR));
    store.entries_mut().save_inspections(vec![inspection(1, "SUCCESS", NOW + 5)], NOW + 5);
    assert_eq!(place(&store), (Station::Ready, NOW + 5));
    // A list of the REST API does not tell the review state, and must not remove the inspection.
    store.save_prs("a/b", vec![fetched(1, NOW + 9)], NOW + 9);
    assert_eq!(place(&store), (Station::Ready, NOW + 5));
}

#[test]
fn a_removed_repo_loses_its_data_and_gets_nothing_back() {
    let mut store = store(&["a/b", "a/c"]);
    store.save_prs("a/b", vec![fetched(1, NOW)], NOW);
    track(&mut store, &["a/c"]);
    // A read that started before the removal ends now.
    store.save_prs("a/b", vec![fetched(2, NOW)], NOW);
    let writes = store.take_writes();
    assert!(writes.contains(&Write::DeleteBlocks { repo: "a/b".into() }));
    assert!(!writes.iter().any(|w| matches!(w, Write::PutBlock { .. })));
    track(&mut store, &["a/b", "a/c"]);
    assert!(store.read(0, |_| true).prs.is_empty());
}

#[test]
fn a_person_gets_only_the_repos_that_they_can_see() {
    let mut store = store(&["a/open", "a/secret"]);
    for repo in ["a/open", "a/secret"] {
        store.save_prs(repo, vec![merged(1, NOW)], NOW);
        let issue = IssueLink {
            url: format!("https://github.com/{repo}/issues/2"),
            number: 2,
            title: "i".into(),
            created_at: NOW - DAY,
            repo: repo.into(),
            pr: 1,
            merged_at: NOW,
        };
        store.entries_mut().save_issues(&[(name(repo, 1), NOW)], vec![(name(repo, 1), vec![issue])], NOW);
    }
    let data = store.read(0, |repo| repo == "a/open");
    assert_eq!((data.repos.len(), data.prs.len(), data.issue_links.len()), (1, 1, 1));
    assert!(!format!("{data:?}").contains("secret"));
}

#[test]
fn a_refused_pr_is_not_asked_again() {
    let mut store = store(&["a/b"]);
    store.save_prs("a/b", vec![merged(1, NOW - DAY), merged(2, NOW), fetched(3, NOW)], NOW);
    let asked = store.entries().without_issues(9);
    assert_eq!(asked, [(name("a/b", 2), NOW), (name("a/b", 1), NOW - DAY)]);
    store.entries_mut().save_issues(&asked, Vec::new(), NOW);
    assert!(store.entries().without_issues(9).is_empty());

    let asked = store.entries().without_timeline(DAY, NOW - 366 * DAY, NOW, 9);
    assert_eq!(asked, [3, 2, 1].map(|number| name("a/b", number)));
    store.entries_mut().save_timelines(&asked, vec![(name("a/b", 3), vec![NOW - 2 * DAY, NOW])], NOW);
    assert!(store.entries().without_timeline(DAY, NOW - 366 * DAY, NOW, 9).is_empty());
    let data = store.read(NOW, |_| true);
    assert_eq!(data.prs[0].activity, [NOW - 2 * DAY, NOW]);
}

#[test]
fn quota_samples_cross_midnight_and_old_ones_go_away() {
    let quota = |remaining| Quota { limit: 5000, remaining, reset_at: NOW };
    let mut store = Store::default();
    for (at, remaining) in [(NOW - 40 * DAY, 1), (NOW - 1000, 2), (NOW, 3), (NOW + 1000, 4)] {
        store.save_quotas(at, Quotas { graphql: quota(remaining), rest: quota(0) });
    }
    let found: Vec<_> =
        store.quota_samples(NOW - 1000, NOW + 1000).iter().map(|s| s.quotas.graphql.remaining).collect();
    assert_eq!(found, [3, 4]);
    assert_eq!(store.quota_samples(0, NOW + DAY).len(), 3);
}

#[test]
fn an_empty_store_saves_nothing() {
    assert!(Store::default().take_writes().is_empty());
}
