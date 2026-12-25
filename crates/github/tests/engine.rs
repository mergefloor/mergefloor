//! Runs the engine against a fake GitHub server.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, Ordering},
};

use jiff::Timestamp;
use mergefloor_core::{
    Millis,
    pull_request::Station,
    span::{DAY, HOUR, MINUTE},
    store::Store,
};
use mergefloor_github::{Engine, GitHub, Next, Pace, now};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::any};

const PAGE: usize = 2;

#[derive(Debug, Clone)]
struct Pr {
    number: u32,
    updated_at: Millis,
    is_merged: bool,
}

#[derive(Debug, Default)]
struct World {
    prs: Vec<Pr>,
    ci: &'static str,
    review: Option<&'static str>,
    /// The points that remain in the GraphQL quota.
    graphql: u32,
    rest: u32,
    /// Answers the next read of a page with this error.
    failure: Option<(u16, &'static str)>,
    /// The kinds of requests, in the order of their arrival.
    requests: Vec<&'static str>,
}

struct Fake {
    server: MockServer,
    world: Arc<Mutex<World>>,
}

fn iso(at: Millis) -> String {
    Timestamp::from_millisecond(at).unwrap().to_string()
}

fn reset_at() -> Millis {
    now() + HOUR
}

impl World {
    fn node(&self, pr: &Pr) -> Value {
        let end = pr.is_merged.then(|| iso(pr.updated_at));
        json!({
            "number": pr.number, "title": format!("PR {}", pr.number), "url": "u", "isDraft": false,
            "reviewDecision": self.review, "createdAt": iso(pr.updated_at - 2 * DAY),
            "updatedAt": iso(pr.updated_at), "mergedAt": end, "closedAt": end, "author": null,
        })
    }

    fn sorted(&self, open_only: bool) -> Vec<Pr> {
        let mut prs: Vec<_> = self.prs.iter().filter(|pr| !open_only || !pr.is_merged).cloned().collect();
        prs.sort_by_key(|pr| std::cmp::Reverse(pr.updated_at));
        prs
    }

    fn page(&mut self, variables: &Value) -> Result<Value, ResponseTemplate> {
        self.requests.push("page");
        if let Some((status, message)) = self.failure.take() {
            return Err(ResponseTemplate::new(status).set_body_json(json!({ "message": message })));
        }
        let prs = self.sorted(!variables["states"].is_null());
        let from: usize = variables["cursor"].as_str().map_or(0, |cursor| cursor.parse().unwrap());
        let nodes: Vec<_> = prs.iter().skip(from).take(PAGE).map(|pr| self.node(pr)).collect();
        let info = json!({ "hasNextPage": from + PAGE < prs.len(), "endCursor": (from + PAGE).to_string() });
        Ok(json!({ "repository": { "pullRequests": { "nodes": nodes, "pageInfo": info } } }))
    }

    fn graphql(&mut self, body: &Value) -> Result<Value, ResponseTemplate> {
        let query = body["query"].as_str().unwrap();
        if query.contains("viewer") {
            let repo = |name: &str| {
                json!({
                    "nameWithOwner": name, "isPrivate": true, "isFork": false, "pushedAt": null,
                    "pullRequests": { "totalCount": 0 }, "repositoryTopics": { "nodes": [{ "topic": { "name": "focus-x" } }] },
                })
            };
            let nodes = ["a/tool-x", "a/tool-y", "a/other"].map(repo);
            return Ok(json!({ "viewer": { "repositories": { "nodes": nodes, "pageInfo": null } } }));
        }
        if query.contains("states:$states") {
            return self.page(&body["variables"]);
        }
        let newest = self.sorted(false).first().map(|pr| json!({ "updatedAt": iso(pr.updated_at) }));
        if query.contains("first:1,") {
            self.requests.push("check");
            return Ok(json!({ "r0": { "pullRequests": { "nodes": [newest] } } }));
        }
        let kind = ["statusCheckRollup", "closingIssuesReferences", "timelineItems"];
        self.requests.push(kind.into_iter().find(|kind| query.contains(kind)).unwrap());
        let issue = json!({ "url": "i/1", "number": 1, "title": "Bug", "createdAt": iso(now() - 9 * DAY) });
        let node = json!({
            "isDraft": false, "reviewDecision": self.review, "mergeable": "MERGEABLE",
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": self.ci } } }] },
            "closingIssuesReferences": { "nodes": [null, issue] },
            "timelineItems": { "nodes": [null, {}, { "createdAt": iso(now() - DAY) }] },
        });
        let asked = self.prs.iter().filter(|pr| query.contains(&format!("p{}: ", pr.number)));
        Ok(
            json!({ "r0": asked.map(|pr| (format!("p{}", pr.number), node.clone())).collect::<serde_json::Map<_, _>>() }),
        )
    }

    fn answer(&mut self, request: &Request) -> ResponseTemplate {
        let ok = |body: Value| ResponseTemplate::new(200).set_body_json(body);
        let reset = reset_at() / 1000;
        match request.url.path() {
            "/rate_limit" => {
                let quota = |remaining| json!({ "limit": 5000, "remaining": remaining, "reset": reset });
                ok(json!({ "resources": { "graphql": quota(self.graphql), "core": quota(self.rest) } }))
            }
            "/graphql" => match self.graphql(&request.body_json().unwrap()) {
                Ok(mut data) => {
                    data["rateLimit"] = json!({ "cost": 1, "remaining": self.graphql, "resetAt": iso(reset_at()) });
                    ok(json!({ "data": data }))
                }
                Err(refusal) => refusal,
            },
            path if path.ends_with("/pulls") => {
                let etag = format!("\"{}\"", self.prs.iter().map(|pr| pr.updated_at).max().unwrap_or_default());
                if request.headers.get("if-none-match").is_some_and(|old| old == etag.as_str()) {
                    self.requests.push("rest unchanged");
                    return ResponseTemplate::new(304);
                }
                self.requests.push("rest");
                let prs = self.sorted(false).into_iter().map(|pr| {
                    json!({
                        "number": pr.number, "title": "New title", "html_url": "u", "draft": false, "user": null,
                        "created_at": iso(pr.updated_at - 2 * DAY), "updated_at": iso(pr.updated_at),
                        "merged_at": null, "closed_at": null,
                    })
                });
                ok(prs.collect()).insert_header("etag", etag.as_str())
            }
            path => panic!("unexpected request {path}"),
        }
    }
}

fn pr(number: u32, updated_at: Millis) -> Pr {
    Pr { number, updated_at, is_merged: false }
}

fn merged(number: u32, updated_at: Millis) -> Pr {
    Pr { is_merged: true, ..pr(number, updated_at) }
}

impl Fake {
    async fn start(prs: Vec<Pr>) -> Self {
        let world = World { prs, ci: "SUCCESS", graphql: 4000, rest: 4000, ..World::default() };
        let (server, world) = (MockServer::start().await, Arc::new(Mutex::new(world)));
        let answering = world.clone();
        let answer = move |request: &Request| answering.lock().unwrap().answer(request);
        Mock::given(any()).respond_with(answer).mount(&server).await;
        Self { server, world }
    }

    fn change(&self, change: impl FnOnce(&mut World)) {
        change(&mut self.world.lock().unwrap());
    }

    /// The requests since the last call.
    fn requests(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.world.lock().unwrap().requests)
    }

    /// An engine that tracks the repo `a/tool-x`.
    fn engine(&self, pace: Pace) -> Engine {
        let mut store = Store::default();
        store.set_repos([("a/tool-x".to_owned(), Vec::new())]);
        let engine = Engine::new(GitHub::new(&self.server.uri()), store, pace);
        engine.set_chosen("a/tool-x", true);
        engine
    }
}

/// Runs steps until no work waits.
async fn run(engine: &Engine) -> Next {
    for _ in 0..50 {
        let step = engine.step().await;
        if step.next != Next::Now {
            return step.next;
        }
    }
    panic!("the engine does not stop");
}

fn open_numbers(engine: &Engine) -> Vec<u32> {
    engine.store().entries().to_inspect(99).into_iter().map(|name| name.number).collect()
}

fn station(engine: &Engine) -> (Station, Millis) {
    let store = engine.store();
    let pr = &store.read(0, |_| true).prs[0].pr;
    (pr.station.unwrap(), pr.station_since.unwrap())
}

#[tokio::test]
async fn the_first_read_gets_old_open_prs_and_the_next_one_only_what_changed() {
    let now = now();
    let old = 500 * DAY;
    let prs = vec![pr(1, now - old), merged(2, now - HOUR), pr(3, now - 2 * HOUR), pr(4, now - 3 * HOUR)];
    let fake = Fake::start(prs).await;
    let engine = fake.engine(Pace::SERVER);
    assert_eq!(run(&engine).await, Next::Idle);
    assert_eq!(open_numbers(&engine), [1, 3, 4]);
    run(&engine).await;
    fake.requests();

    fake.change(|world| world.prs[2] = merged(3, now - MINUTE));
    run(&engine).await;
    // The changed PR and the old watermark share page 1. Page 2 proves the end.
    assert_eq!(fake.requests()[..3], ["check", "page", "page"]);
    assert_eq!(open_numbers(&engine), [1, 4]);
}

#[tokio::test]
async fn a_check_without_a_change_reads_no_pages() {
    let fake = Fake::start(vec![pr(1, now() - DAY)]).await;
    let engine = fake.engine(Pace::SERVER);
    run(&engine).await;
    run(&engine).await;
    fake.requests();
    run(&engine).await;
    assert_eq!(fake.requests(), ["check"]);
}

#[tokio::test]
async fn small_steps_give_the_same_data_as_large_ones() {
    let prs: Vec<_> = (1..=30).map(|n| merged(n, now() - Millis::from(n) * HOUR)).collect();
    let fake = Fake::start(prs).await;
    let engine = fake.engine(Pace { requests: 20, ..Pace::SERVER });
    let steps = AtomicU32::new(0);
    while engine.step().await.next == Next::Now {
        assert!(fake.requests().len() <= 20, "a step made too many requests");
        assert!(steps.fetch_add(1, Ordering::Relaxed) < 20, "the engine does not stop");
    }
    assert_eq!(engine.store().read(0, |_| true).prs.len(), 30);
}

#[tokio::test]
async fn the_wait_starts_at_the_move_and_a_new_list_keeps_the_inspection() {
    let start = now();
    let fake = Fake::start(vec![pr(1, start - DAY)]).await;
    let engine = fake.engine(Pace { inspect: 0, full_inspect: 0, ..Pace::SERVER });
    run(&engine).await;
    assert_eq!(station(&engine), (Station::Ready, start - DAY));
    fake.change(|world| world.prs[0].updated_at = start - MINUTE);
    run(&engine).await;
    assert_eq!(station(&engine), (Station::Ready, start - DAY));
    fake.change(|world| world.ci = "FAILURE");
    run(&engine).await;
    let (station, since) = station(&engine);
    assert!(station == Station::CiFailed && since >= start);
}

#[tokio::test]
async fn two_low_quotas_stop_all_reads_until_the_reset() {
    let fake = Fake::start(vec![pr(1, now() - DAY)]).await;
    fake.change(|world| (world.graphql, world.rest) = (10, 10));
    let engine = fake.engine(Pace::SERVER);
    let Next::At(until) = run(&engine).await else { panic!("the engine must wait") };
    assert!((until - reset_at()).abs() < MINUTE);
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn a_rate_limit_stops_the_step_and_a_refusal_does_not() {
    let fake = Fake::start(vec![pr(1, now() - DAY)]).await;
    let engine = fake.engine(Pace::SERVER);
    fake.change(|world| world.failure = Some((403, "You have exceeded a secondary rate limit")));
    let Next::At(until) = run(&engine).await else { panic!("the engine must wait") };
    assert!(until > now() + MINUTE / 2);
    assert_eq!(engine.store().repo("a/tool-x").unwrap().tracked.error, None);

    fake.change(|world| world.failure = Some((403, "Resource not accessible")));
    assert_eq!(run(&engine).await, Next::Idle);
    let error = engine.store().repo("a/tool-x").unwrap().tracked.error.clone();
    assert!(error.unwrap().contains("Resource not accessible"));
}

#[tokio::test]
async fn a_failed_read_loses_no_pr() {
    let start = now();
    let fake = Fake::start(vec![pr(1, start - HOUR)]).await;
    let engine = fake.engine(Pace::SERVER);
    run(&engine).await;
    fake.change(|world| {
        world.prs.extend([pr(2, start - 3 * MINUTE), pr(3, start - 2 * MINUTE), pr(4, start - MINUTE)]);
        world.failure = Some((502, "Bad gateway"));
    });
    assert!(matches!(engine.step().await.next, Next::At(_)));
    run(&engine).await;
    assert_eq!(engine.store().read(0, |_| true).prs.len(), 4);
}

#[tokio::test]
async fn rest_works_keeps_the_review_state_and_leaves_the_inspection_to_graphql() {
    let start = now();
    let fake = Fake::start(vec![pr(1, start - DAY)]).await;
    let engine = fake.engine(Pace { inspect: 0, full_inspect: 0, ..Pace::SERVER });
    fake.change(|world| world.review = Some("CHANGES_REQUESTED"));
    run(&engine).await;
    fake.requests();
    fake.change(|world| {
        world.graphql = 10;
        world.prs[0].updated_at = start - HOUR;
    });
    run(&engine).await;
    assert_eq!(fake.requests(), ["rest", "rest"]);
    {
        let store = engine.store();
        let pr = &store.read(0, |_| true).prs[0].pr;
        assert_eq!((pr.title.as_str(), pr.station), ("New title", Some(Station::Changes)));
    }
    run(&engine).await;
    assert_eq!(fake.requests(), ["rest unchanged"]);
}

#[tokio::test]
async fn each_merged_pr_gives_its_issues_once() {
    let merged_at = now() - DAY;
    let fake = Fake::start(vec![merged(1, merged_at), pr(2, merged_at)]).await;
    let engine = fake.engine(Pace::SERVER);
    run(&engine).await;
    run(&engine).await;
    let reads = fake.requests().into_iter().filter(|kind| *kind == "closingIssuesReferences").count();
    assert_eq!(reads, 1);
    let store = engine.store();
    let links = store.read(0, |_| true).issue_links;
    assert_eq!(links.len(), 1);
    assert_eq!((links[0].repo.as_str(), links[0].pr, links[0].number), ("a/tool-x", 1, 1));
}

#[tokio::test]
async fn patterns_add_matching_repos_and_keep_the_chosen_ones() {
    let fake = Fake::start(Vec::new()).await;
    let engine = fake.engine(Pace::SERVER);
    let names = || engine.store().repos().map(|r| r.tracked.name.clone()).collect::<Vec<_>>();
    engine.set_pattern("a/tool-*", true);
    engine.apply_choice().await.unwrap();
    assert_eq!(names(), ["a/tool-x", "a/tool-y"]);
    assert_eq!(engine.store().repo("a/tool-y").unwrap().tracked.topics, ["focus-x"]);
    engine.set_pattern("a/tool-*", false);
    engine.apply_choice().await.unwrap();
    assert_eq!(names(), ["a/tool-x"]);
}
