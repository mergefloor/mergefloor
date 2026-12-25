use mergefloor_core::repos::{Area, AreaFinder, RepoFilter, TrackedRepo, read_areas, with_topic_areas};
use serde_json::json;

fn repo(name: &str, topics: &[&str]) -> TrackedRepo {
    TrackedRepo {
        name: name.into(),
        watermark: None,
        synced_at: None,
        error: None,
        topics: topics.iter().map(|t| (*t).into()).collect(),
    }
}

fn areas() -> Vec<Area> {
    read_areas(&json!([
        { "name": "Coding", "patterns": "fl/*", "slot": 0 },
        { "name": "Docs", "patterns": "fl/docs-*, fl/landing", "slot": 2 },
        { "name": "Factory", "patterns": "me/tool-*", "slot": 1 },
    ]))
    .unwrap()
}

#[test]
fn a_filter_holds_patterns_exact_names_and_parts_of_names() {
    let repos = ["my-org/web", "my-org/.centy", "me/tool-code", "me/social", "acme/app", "acme/app-web"];
    let pick = |filter: &str| -> Vec<_> {
        let filter = RepoFilter::new(filter);
        repos.into_iter().filter(|r| filter.matches(r, "")).collect()
    };
    assert_eq!(pick(" , "), repos);
    assert_eq!(pick("my-org/*"), repos[..2]);
    assert_eq!(pick("MY-ORG/*, me/tool-*"), repos[..3]);
    assert_eq!(pick("acme/app"), ["acme/app"]);
    assert_eq!(pick("social"), ["me/social"]);
    assert_eq!(pick("*/app"), ["acme/app"]);
    assert!(pick("my-org/(x)*").is_empty() && pick("*").is_empty() && pick("acme/ap?").is_empty());
}

#[test]
fn the_most_exact_pattern_wins_and_the_area_filter_uses_the_same_rule() {
    let areas = areas();
    let finder = AreaFinder::new(&areas, &[]);
    let names = ["fl/web", "fl/docs-site", "fl/landing", "me/tool-x", "me/social"];
    assert_eq!(names.map(|name| finder.area_of(name)), ["Coding", "Docs", "Docs", "Factory", "Other"]);
    let filter = RepoFilter::new("area:coding, me/social");
    let picked: Vec<_> = names.into_iter().filter(|name| filter.matches(name, finder.area_of(name))).collect();
    assert_eq!(picked, ["fl/web", "me/social"]);
}

#[test]
fn areas_from_a_person_are_checked_and_keep_their_colors() {
    let long = "a/b,".repeat(51);
    for wrong in [
        json!("text"),
        json!([{ "name": "Other", "patterns": "a/b" }]),
        json!([{ "name": "A", "patterns": "nope" }]),
        json!([{ "name": "A", "patterns": "*/b" }]),
        json!([{ "name": "A", "patterns": "topic:-x" }]),
        json!([{ "name": "A", "patterns": long }]),
        json!([{ "name": "A" }]),
        json!([null]),
        json!([{ "name": "A", "patterns": "a/b" }, { "name": "a", "patterns": "a/c" }]),
        json!(vec![json!({}); 8]),
    ] {
        assert!(read_areas(&wrong).is_err(), "{wrong}");
    }
    let input = json!([{ "name": "New", "patterns": "a/b" }, { "name": "Old", "patterns": "a/c,a/d-*", "slot": 0 }]);
    let area = |name: &str, patterns: &str, slot| Area { name: name.into(), patterns: patterns.into(), slot };
    assert_eq!(read_areas(&input), Ok(vec![area("New", "a/b", 1), area("Old", "a/c, a/d-*", 0)]));
}

#[test]
fn a_focus_topic_makes_an_area_and_wins_over_all_rules() {
    let repos = [
        repo("fl/web", &["rust"]),
        repo("fl/ads", &["focus-social-media"]),
        repo("me/tool-x", &["focus-coding"]),
        repo("zz/tool", &["cli"]),
        repo("fl/docs-x", &["cli"]),
    ];
    let mut rules = areas();
    rules.push(Area { name: "Tools".into(), patterns: "topic:cli".into(), slot: 3 });
    let all = with_topic_areas(&rules, &repos.each_ref());
    assert_eq!(all[4..], [Area { name: "Social media".into(), patterns: String::new(), slot: 4 }]);
    let finder = AreaFinder::new(&all, &repos.each_ref());
    let found: Vec<_> = repos.iter().map(|r| finder.area_of(&r.name)).collect();
    assert_eq!(found, ["Coding", "Social media", "Coding", "Tools", "Tools"]);
}
