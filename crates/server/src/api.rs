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
};
use mergefloor_github::{AvailableRepo, Error, now};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_stream::wrappers::BroadcastStream;

use crate::{
    page,
    runner::{Event, Runner},
};

const PING: Duration = Duration::from_secs(25);

type App = State<Arc<Runner>>;
type Answer<T> = Result<T, Problem>;

/// An error that the page shows.
struct Problem(StatusCode, String);

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        Self(StatusCode::BAD_GATEWAY, error.to_string())
    }
}

impl From<anyhow::Error> for Problem {
    fn from(error: anyhow::Error) -> Self {
        tracing::error!("Request failed: {error:#}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"))
    }
}

fn bad_request(reason: &impl ToString) -> Problem {
    Problem(StatusCode::BAD_REQUEST, reason.to_string())
}

pub fn router(runner: Arc<Runner>, hosts: Vec<String>) -> Router {
    let hosts: Arc<[String]> = hosts.into();
    let router = Router::new()
        .route("/api/dashboard", get(dashboard))
        .route("/api/live", get(live))
        .route("/api/available", get(available))
        .route("/api/repos", post(add_repo))
        .route("/api/repos/{owner}/{name}", delete(remove_repo))
        .route("/api/areas", put(set_areas))
        .route("/api/sync", post(sync))
        .fallback(get(page::file))
        .with_state(runner)
        .layer(middleware::from_fn(move |request, next| check_host(hosts.clone(), request, next)));
    mergefloor_web::protect(router)
}

/// The page shows data of private repos. This check stops DNS rebinding from other sites.
async fn check_host(hosts: Arc<[String]>, request: Request, next: Next) -> Response {
    let host = request.headers().get(header::HOST).and_then(|host| host.to_str().ok()?.parse::<Authority>().ok());
    match host {
        Some(host) if hosts.iter().any(|known| known == host.host()) => next.run(request).await,
        _ => (StatusCode::FORBIDDEN, "Unknown host").into_response(),
    }
}

async fn dashboard(State(runner): App, Query(query): Query<dashboard::Query>) -> Answer<Json<Value>> {
    let now = now();
    let request = dashboard::Request::read(&query, now).map_err(|error| bad_request(&error))?;
    let mut answer = {
        let patterns = runner.engine.patterns();
        let store = runner.engine.store();
        let mut data = store.read(request.prs_since(), |_| true);
        data.patterns = patterns;
        data.areas = store.areas("");
        data.quota_samples = store.quota_samples(request.samples_since(now), now);
        serde_json::to_value(build_dashboard(&data, &request, now)).map_err(anyhow::Error::from)?
    };
    answer["host"] = gethostname::gethostname().to_string_lossy().into();
    answer["sync"] = serde_json::to_value(runner.status()).map_err(anyhow::Error::from)?;
    let Some(path) = query.path else { return Ok(Json(answer)) };
    match read_path(&answer, &path) {
        Some(value) => Ok(Json(json!({ "path": path, "value": value }))),
        None => Err(Problem(StatusCode::NOT_FOUND, format!("Nothing at {path}"))),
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

async fn add_repo(State(runner): App, body: Option<Json<NewRepo>>) -> Answer<(StatusCode, Json<Value>)> {
    let name = body.map(|Json(body)| body.name).filter(|name| is_trackable(name));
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
            return Err(Problem(StatusCode::CONFLICT, format!("The pattern {pattern} tracks this repo")));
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

async fn set_areas(State(runner): App, body: Option<Json<Value>>) -> Answer<Response> {
    let areas = read_areas(&body.map(|Json(body)| body).unwrap_or_default()).map_err(|error| bad_request(&error))?;
    runner.engine.set_areas("", &areas);
    runner.save()?;
    Ok(Json(areas).into_response())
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
    use tower::ServiceExt;

    use super::*;
    use crate::{database::Database, demo, token::TokenSource};

    fn app() -> Router {
        app_with(Database::in_memory().unwrap())
    }

    fn app_with(database: Database) -> Router {
        let runner = Runner::new(demo::engine(), database, TokenSource::Fixed("x".into()), 30, 600);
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

    #[tokio::test]
    async fn refuses_other_hosts_and_other_sites() {
        let app = app();
        let request = Request::builder().uri("/api/dashboard").header(header::HOST, "evil.test");
        let answer = app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN);
        let (status, _) = send(&app, "POST", "/api/sync", "http://evil.test", Value::Null).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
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
    async fn a_request_after_a_failed_save_saves_the_change() {
        let folder = std::env::temp_dir().join(format!("mergefloor-failed-save-{}", std::process::id()));
        let path = folder.join("test.db");
        let (database, _) = Database::open(&path).unwrap();
        let app = app_with(database);
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("CREATE TRIGGER t BEFORE INSERT ON docs BEGIN SELECT RAISE(ABORT, 'full'); END").unwrap();
        let areas = json!([{ "name": "Site", "patterns": "acme/web" }]);
        let answer = write(&app, "PUT", "/api/areas", areas.clone()).await;
        assert_eq!(answer.0, StatusCode::INTERNAL_SERVER_ERROR);
        other.execute_batch("DROP TRIGGER t").unwrap();
        assert_eq!(write(&app, "PUT", "/api/areas", areas).await.0, StatusCode::OK);
        let saved: String =
            other.query_row("SELECT body FROM docs WHERE key = 'areas:'", [], |row| row.get(0)).unwrap();
        assert!(saved.contains("Site"), "{saved}");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn serves_the_page_from_the_binary() {
        let app = app();
        for path in ["/", "/app.js", "/vendor/chart.js"] {
            assert_eq!(read(&app, path).await.0, StatusCode::OK, "{path}");
        }
        assert_eq!(read(&app, "/../Cargo.toml").await.0, StatusCode::NOT_FOUND);
    }
}
