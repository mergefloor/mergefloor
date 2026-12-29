//! The HTTP interface of the server.

use std::{convert::Infallible, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{StatusCode, header, uri::Authority},
    middleware::{self, Next},
    response::{IntoResponse, Response, Sse, sse},
    routing::{delete, get, post, put},
};
use futures_util::{Stream, StreamExt, stream};
use mergefloor_core::{
    dashboard::{self, build_dashboard},
    path::read_path,
    repos::{RepoFilter, is_pattern, is_trackable, read_areas},
    store::limits::read_limits,
};
use mergefloor_github::{AvailableRepo, now};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_stream::wrappers::BroadcastStream;

use crate::{
    page,
    problem::{Body as Sent, Problem, bad_request, trace},
    runner::{Event, Runner},
};

const PING: Duration = Duration::from_secs(25);

type App = State<Arc<Runner>>;
type Answer<T> = Result<T, Problem>;

pub fn router(runner: Arc<Runner>, hosts: Vec<String>) -> Router {
    let hosts: Arc<[String]> = hosts.into();
    let router = Router::new()
        .route("/api/dashboard", get(dashboard))
        .route("/api/live", get(live))
        .route("/api/available", get(available))
        .route("/api/repos", post(add_repo))
        .route("/api/repos/{owner}/{name}", delete(remove_repo))
        .route("/api/areas", put(set_areas))
        .route("/api/limits", put(set_limits))
        .route("/api/sync", post(sync))
        .fallback(get(page::file))
        .with_state(runner)
        .layer(middleware::from_fn(move |request, next| check_host(hosts.clone(), request, next)));
    mergefloor_web::protect(router).layer(middleware::from_fn(trace))
}

/// The page shows data of private repos. This check stops DNS rebinding from other sites.
async fn check_host(hosts: Arc<[String]>, request: Request, next: Next) -> Response {
    let host = request.headers().get(header::HOST).and_then(|host| host.to_str().ok()?.parse::<Authority>().ok());
    match host {
        Some(host) if hosts.iter().any(|known| known == host.host()) => next.run(request).await,
        _ => Problem::Told(StatusCode::FORBIDDEN, "Unknown host. Add its name to ALLOWED_HOSTS of the server".into())
            .into_response(),
    }
}

async fn dashboard(State(runner): App, Query(query): Query<dashboard::Query>) -> Answer<Json<Value>> {
    let now = now();
    let request = dashboard::Request::read(&query, now).map_err(|error| bad_request(&error))?;
    let (mut answer, notice) = {
        let patterns = runner.engine.patterns();
        let store = runner.engine.store();
        let mut data = store.read(request.prs_since(), |_| true);
        data.patterns = patterns;
        data.areas = store.areas("");
        let limits = store.limits("").map_err(|error| Problem::from(error).report().1);
        let notice = limits.as_ref().err().cloned();
        data.limits = limits.unwrap_or_default();
        data.quota_samples = store.quota_samples(request.samples_since(now), now);
        (serde_json::to_value(build_dashboard(&data, &request, now))?, notice)
    };
    answer["host"] = gethostname::gethostname().to_string_lossy().into();
    answer["sync"] = serde_json::to_value(runner.status())?;
    answer["limitsNotice"] = notice.into();
    let Some(path) = query.path else { return Ok(Json(answer)) };
    match read_path(&answer, &path) {
        Some(value) => Ok(Json(json!({ "path": path, "value": value }))),
        None => Err(Problem::Told(StatusCode::NOT_FOUND, format!("Nothing at {path}"))),
    }
}

/// Tells the page when data changes. An open stream also switches the server to live checks.
async fn live(State(runner): App) -> Sse<impl Stream<Item = Result<sse::Event, Infallible>>> {
    let changes = BroadcastStream::new(runner.watch());
    let first = stream::iter([Event::Status]);
    // A slow page can lose events. It then reads all data again.
    let events = first.chain(changes.map(|event| event.unwrap_or(Event::Change)));
    let send = move |event| {
        let name = if event == Event::Change { "change" } else { "status" };
        let status = serde_json::to_string(&runner.status()).unwrap_or_default();
        Ok(sse::Event::default().event(name).data(status))
    };
    Sse::new(events.map(send)).keep_alive(sse::KeepAlive::new().interval(PING))
}

async fn available(State(runner): App) -> Answer<Json<Vec<AvailableRepo>>> {
    runner.refresh_token().await;
    Ok(Json(runner.engine.available().await?.to_vec()))
}

#[derive(Debug, Deserialize)]
struct NewRepo {
    name: String,
}

async fn add_repo(State(runner): App, Sent(body): Sent<NewRepo>) -> Answer<(StatusCode, Json<Value>)> {
    let name = Some(body.name).filter(|name| is_trackable(name));
    let name = name.ok_or_else(|| bad_request(&"Use the form owner/repo or owner/name-*"))?;
    runner.refresh_token().await;
    let name = if is_pattern(&name) {
        runner.engine.set_pattern(&name, true);
        name
    } else {
        let name = runner.engine.github.canonical_name(&name).await?;
        runner.engine.set_chosen(&name, true);
        name
    };
    apply(&runner).await?;
    runner.sync();
    Ok((StatusCode::CREATED, Json(json!({ "name": name }))))
}

async fn remove_repo(State(runner): App, Path((owner, name)): Path<(String, String)>) -> Answer<StatusCode> {
    let name = format!("{owner}/{name}");
    if is_pattern(&name) {
        runner.engine.set_pattern(&name, false);
    } else {
        let patterns = runner.engine.patterns();
        if let Some(pattern) = patterns.iter().find(|pattern| RepoFilter::new(pattern).matches(&name, "")) {
            return Err(Problem::Told(StatusCode::CONFLICT, format!("The pattern {pattern} tracks this repo")));
        }
        runner.engine.set_chosen(&name, false);
    }
    runner.refresh_token().await;
    apply(&runner).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Tracks what the person chose. The choice stays saved when GitHub does not answer.
async fn apply(runner: &Runner) -> Answer<()> {
    let result = runner.engine.apply_choice().await;
    runner.save()?;
    Ok(result?)
}

async fn set_areas(State(runner): App, Sent(body): Sent<Value>) -> Answer<Response> {
    let areas = read_areas(&body).map_err(|error| bad_request(&error))?;
    runner.engine.set_areas("", &areas);
    runner.save()?;
    Ok(Json(areas).into_response())
}

async fn set_limits(State(runner): App, Sent(body): Sent<Value>) -> Answer<Response> {
    let limits = read_limits(&body).map_err(|error| bad_request(&error))?;
    runner.engine.store().set_limits("", &limits);
    runner.save()?;
    Ok(Json(limits).into_response())
}

async fn sync(State(runner): App) -> StatusCode {
    runner.engine.forget_repo_list();
    runner.sync();
    StatusCode::ACCEPTED
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use http_body_util::BodyExt;
    use mergefloor_core::store::Store;
    use tower::ServiceExt;

    use super::*;
    use crate::{database::Database, demo, token::TokenSource};

    fn app() -> Router {
        let runner =
            Runner::new(demo::engine(), Database::in_memory().unwrap(), TokenSource::Fixed("x".into()), 30, 600);
        router(Arc::new(runner), vec!["localhost".into()])
    }

    async fn send(app: &Router, method: &str, path: &str, origin: &str, body: Value) -> (StatusCode, Value) {
        let request = Request::builder().method(method).uri(path).header(header::HOST, "localhost:4870");
        let request = request.header(header::ORIGIN, origin).header(header::CONTENT_TYPE, "application/json");
        let answer = app.clone().oneshot(request.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let status = answer.status();
        let body = answer.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    async fn read(app: &Router, path: &str) -> (StatusCode, Value) {
        send(app, "GET", path, "http://localhost:4870", Value::Null).await
    }

    async fn write(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        send(app, method, path, "http://localhost:4870", body).await
    }

    fn has_code(answer: &Value) -> bool {
        answer["error"].as_str().is_some_and(|text| text.contains(". Code: "))
    }

    #[tokio::test]
    async fn refuses_other_hosts_and_other_sites() {
        let app = app();
        let request = Request::builder().uri("/api/dashboard").header(header::HOST, "evil.test");
        let answer = app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN);
        let (status, refused) = send(&app, "POST", "/api/sync", "http://evil.test", Value::Null).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(has_code(&refused), "{refused}");
        assert_eq!(write(&app, "POST", "/api/sync", Value::Null).await.0, StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn gives_the_dashboard_or_one_value_of_it() {
        let app = app();
        let (status, all) = read(&app, "/api/dashboard?window=30d&filter=acme/web").await;
        assert_eq!((status, all["repos"].as_array().unwrap().len()), (StatusCode::OK, 1));
        assert_eq!(all["tracked"].as_array().unwrap().len(), 7);
        let (_, one) = read(&app, "/api/dashboard?window=30d&filter=acme/web&path=total.open").await;
        assert_eq!(one, json!({ "path": "total.open", "value": all["total"]["open"] }));
        assert_eq!(read(&app, "/api/dashboard?path=total.nope").await.0, StatusCode::NOT_FOUND);
        assert_eq!(read(&app, "/api/dashboard?window=2h").await.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn checks_the_names_of_repos_and_areas() {
        let app = app();
        for name in ["nope", "*/*"] {
            let answer = write(&app, "POST", "/api/repos", json!({ "name": name })).await;
            assert_eq!(answer.0, StatusCode::BAD_REQUEST);
        }
        assert_eq!(write(&app, "DELETE", "/api/repos/acme/web", Value::Null).await.0, StatusCode::CONFLICT);
        assert_eq!(write(&app, "PUT", "/api/areas", json!([{ "name": "A" }])).await.0, StatusCode::BAD_REQUEST);
        let areas = json!([{ "name": "Site", "patterns": "acme/web" }]);
        assert_eq!(write(&app, "PUT", "/api/areas", areas).await.0, StatusCode::OK);
        assert_eq!(read(&app, "/api/dashboard?path=areas[Site].slot").await.1["value"], 0);
    }

    #[tokio::test]
    async fn keeps_the_limits() {
        let app = app();
        assert_eq!(write(&app, "PUT", "/api/limits", json!({ "total.open": -1 })).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(write(&app, "PUT", "/api/limits", json!({ "total.open": 5 })).await.0, StatusCode::OK);
        assert_eq!(read(&app, "/api/dashboard").await.1["limits"], json!({ "total.open": 5.0 }));
    }

    #[tokio::test]
    async fn tells_that_the_limits_are_not_readable() {
        let runner =
            Runner::new(demo::engine(), Database::in_memory().unwrap(), TokenSource::Fixed("x".into()), 30, 600);
        *runner.engine.store() = Store::load([("limits:".into(), "[]".into())], []).unwrap();
        let app = router(Arc::new(runner), vec!["localhost".into()]);
        let (status, answer) = read(&app, "/api/dashboard").await;
        assert_eq!(status, StatusCode::OK);
        let notice = answer["limitsNotice"].as_str().unwrap();
        assert!(notice.contains("not readable") && notice.contains(". Code: "), "{notice}");
    }

    #[tokio::test]
    async fn tells_what_is_wrong_with_a_body() {
        let text = |answer: (StatusCode, Value)| (answer.0, answer.1["error"].as_str().unwrap().to_owned());
        let app = app();
        let request = Request::builder().method("PUT").uri("/api/limits").header(header::HOST, "localhost:4870");
        let request =
            request.header(header::ORIGIN, "http://localhost:4870").header(header::CONTENT_TYPE, "application/json");
        let answer = app.clone().oneshot(request.body(Body::from("{")).unwrap()).await.unwrap();
        assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
        let body = answer.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&body).contains("not valid JSON"));
        let (_, refused) = text(write(&app, "PUT", "/api/limits", json!([])).await);
        assert!(refused.contains("no object with max values") && refused.contains("Code: "), "{refused}");
    }

    #[tokio::test]
    async fn serves_the_page_from_the_binary() {
        let app = app();
        for path in ["/", "/app.js", "/vendor/chart.js"] {
            assert_eq!(read(&app, path).await.0, StatusCode::OK, "{path}");
        }
        let (status, missing) = read(&app, "/../Cargo.toml").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(has_code(&missing), "{missing}");
    }
}
