//! The addresses of the hosted version.

use axum::{
    Form, Json, Router,
    extract::{FromRef, FromRequestParts, Query, State, rejection::JsonRejection},
    http::{HeaderValue, StatusCode, header, request::Parts},
    middleware::map_response,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post, put},
};
use axum_extra::extract::{CookieJar, PrivateCookieJar, cookie::Key};
use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use mergefloor_core::dashboard;
use mergefloor_github::{GitHub, Installation};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use url::Url;
use uuid::Uuid;
use worker::{Env, console_error};

use crate::{
    command::{Asker, Command},
    problem::{PageProblem, Problem, Result},
    session::{self, ACCOUNT, LOGIN, Login, SESSION, Session},
    settings::{is_allowed, oauth_app, text},
    webhook,
};

const APP: &str = include_str!("../../../public/index.html");
const SIGN_IN: &str = include_str!("../pages/signin.html");
const INSTALL: &str = include_str!("../pages/install.html");
const ONE_YEAR: &str = "max-age=31536000";

type PageResult<T> = std::result::Result<T, PageProblem>;

#[derive(Clone)]
pub struct App {
    pub env: Arc<Env>,
    key: Key,
}

impl FromRef<App> for Key {
    fn from_ref(app: &App) -> Self {
        app.key.clone()
    }
}

pub fn router(env: Env) -> worker::Result<Router> {
    let key = session::key(&env).map_err(|problem| worker::Error::RustError(format!("{problem:?}")))?;
    let router = Router::new()
        .route("/", get(start))
        .route("/login", get(login))
        .route("/auth/callback", get(callback))
        .route("/logout", post(logout))
        .route("/accounts/refresh", post(refresh_accounts))
        .route("/accounts/select", post(select_account))
        .route("/api/me", get(me))
        .route("/api/dashboard", get(dashboard))
        .route("/api/areas", put(set_areas))
        .route("/api/limits", put(set_limits))
        .route("/api/sync", post(sync))
        .route("/webhooks/github", post(webhook::receive))
        .with_state(App { env: Arc::new(env), key })
        .layer(map_response(async |mut response: Response| {
            let headers = response.headers_mut();
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            headers.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static(ONE_YEAR));
            response
        }));
    Ok(mergefloor_web::protect(router))
}

/// The person who signed in, and the account that they look at.
struct SignedIn {
    session: Session,
    chosen: Option<u64>,
}

impl FromRequestParts<App> for SignedIn {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let jar = PrivateCookieJar::from_headers(&parts.headers, app.key.clone());
        let session = SESSION.open(&jar).ok_or_else(|| Problem::refused(StatusCode::UNAUTHORIZED, "Sign in again"))?;
        let account = CookieJar::from_headers(&parts.headers).get(ACCOUNT.name).map(|c| c.value().parse().ok());
        Ok(Self { session, chosen: account.flatten() })
    }
}

impl SignedIn {
    /// The account of this request. The cookie can only choose from the accounts in the session.
    fn account(&self, app: &App) -> Result<&Installation> {
        let installations = &self.session.installations;
        let chosen = installations.iter().find(|i| Some(i.id) == self.chosen).or(installations.first());
        match chosen {
            Some(account) if is_allowed(&app.env, &account.account)? => Ok(account),
            _ => Err(Problem::refused(StatusCode::FORBIDDEN, "No account")),
        }
    }

    fn asker(&self) -> Asker {
        Asker { user: self.session.user, token: self.session.token.clone() }
    }

    async fn ask(&self, app: &App, command: Command) -> Result<Response> {
        let answer = command.send(&app.env, self.account(app)?.id).await?;
        let status = StatusCode::from_u16(answer.status_code()).map_err(Problem::failed)?;
        let answer: axum::http::Response<worker::Body> = answer.try_into()?;
        Ok((status, [(header::CONTENT_TYPE, "application/json")], axum::body::Body::new(answer.into_body()))
            .into_response())
    }
}

fn as_person(token: &str) -> GitHub {
    let github = GitHub::default();
    github.set_token(token);
    github
}

/// The accounts of this person that can use the service.
async fn read_installations(app: &App, token: &str) -> Result<Vec<Installation>> {
    let mut found = Vec::new();
    for installation in as_person(token).installations().await? {
        if is_allowed(&app.env, &installation.account)? {
            let (id, account) = (installation.id, installation.account.clone());
            Command::Begin { installation: id, account }.run(&app.env, id).await?;
            found.push(installation);
        }
    }
    Ok(found)
}

async fn start(jar: PrivateCookieJar) -> Html<String> {
    match SESSION.open::<Session>(&jar) {
        None => Html(SIGN_IN.into()),
        Some(session) if session.installations.is_empty() => Html(INSTALL.into()),
        Some(_) => Html(APP.replacen("<html lang=\"en\">", "<html lang=\"en\" data-mode=\"hosted\">", 1).replacen(
            "</head>",
            "  <script src=\"/hosted/hosted.js\" type=\"module\"></script>\n</head>",
            1,
        )),
    }
}

fn callback_url(headers: &axum::http::HeaderMap) -> Result<String> {
    let host = headers.get(header::HOST).and_then(|host| host.to_str().ok());
    Ok(format!("https://{}/auth/callback", host.ok_or_else(|| Problem::failed("no host"))?))
}

async fn login(
    State(app): State<App>,
    headers: axum::http::HeaderMap,
    jar: PrivateCookieJar,
) -> PageResult<(PrivateCookieJar, Redirect)> {
    let random = || format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let login = Login { state: random(), verifier: random() };
    let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&login.verifier));
    let url = Url::parse_with_params(
        "https://github.com/login/oauth/authorize",
        [
            ("client_id", text(&app.env, "APP_CLIENT_ID")?.as_str()),
            ("redirect_uri", &callback_url(&headers)?),
            ("state", &login.state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ],
    );
    let url = url.map_err(Problem::failed)?;
    Ok((LOGIN.seal(jar, &login)?, Redirect::to(url.as_str())))
}

#[derive(Debug, Deserialize)]
struct Callback {
    code: Option<String>,
    state: Option<String>,
}

#[worker::send]
async fn callback(
    State(app): State<App>,
    headers: axum::http::HeaderMap,
    Query(query): Query<Callback>,
    jar: PrivateCookieJar,
) -> PageResult<(PrivateCookieJar, Redirect)> {
    let login: Option<Login> = LOGIN.open(&jar);
    let jar = jar.remove(LOGIN.empty());
    let failed = Redirect::to("/?problem=signin");
    let (Some(login), Some(code)) = (login, query.code) else { return Ok((jar, failed)) };
    if query.state.as_ref() != Some(&login.state) {
        return Ok((jar, failed));
    }
    let github = GitHub::default();
    let token = github.sign_in(&oauth_app(&app.env)?, &code, &callback_url(&headers)?, &login.verifier).await?;
    // GitHub refuses a code that is old or used. A new sign-in solves this.
    let Some(token) = token else { return Ok((jar, failed)) };
    let person = as_person(&token).person().await?;
    let installations = read_installations(&app, &token).await?;
    let session = Session { user: person.id, login: person.login, token, installations };
    Ok((SESSION.seal(jar, &session)?, Redirect::to("/")))
}

#[worker::send]
async fn logout(
    State(app): State<App>,
    jar: PrivateCookieJar,
    accounts: CookieJar,
) -> PageResult<(PrivateCookieJar, CookieJar, Redirect)> {
    if let Some(session) = SESSION.open::<Session>(&jar) {
        for installation in &session.installations {
            // A failure does not stop the sign-out. The person must always be able to leave.
            if let Err(problem) = (Command::Forget { user: session.user }).run(&app.env, installation.id).await {
                console_error!("Cannot forget a person: {problem:?}");
            }
        }
        // The token ends by itself after 8 hours, so a failure here does not stop the sign-out either.
        let ended = match oauth_app(&app.env) {
            Ok(oauth) => GitHub::default().end_token(&oauth, &session.token).await.map_err(|error| error.to_string()),
            Err(problem) => Err(format!("{problem:?}")),
        };
        if let Err(error) = ended {
            console_error!("Cannot end a token: {error}");
        }
    }
    Ok((jar.remove(SESSION.empty()), accounts.remove(ACCOUNT.empty()), Redirect::to("/")))
}

/// Reads the accounts again, after a person installed the app on one more account.
#[worker::send]
async fn refresh_accounts(State(app): State<App>, jar: PrivateCookieJar) -> PageResult<(PrivateCookieJar, Redirect)> {
    let Some((session, ends_at)) = SESSION.open_until::<Session>(&jar) else { return Ok((jar, Redirect::to("/"))) };
    let installations = read_installations(&app, &session.token).await?;
    // The session ends with the token of GitHub, so a refresh keeps the end.
    Ok((SESSION.seal_until(jar, &Session { installations, ..session }, ends_at)?, Redirect::to("/")))
}

#[derive(Debug, Deserialize)]
struct Selection {
    id: u64,
}

async fn select_account(person: SignedIn, jar: CookieJar, Form(selection): Form<Selection>) -> (CookieJar, Redirect) {
    let is_known = person.session.installations.iter().any(|i| i.id == selection.id);
    let jar = if is_known { jar.add(ACCOUNT.cookie(selection.id.to_string())) } else { jar };
    (jar, Redirect::to("/"))
}

async fn me(State(app): State<App>, person: SignedIn) -> Result<Json<Value>> {
    let slug = text(&app.env, "APP_SLUG")?;
    Ok(Json(json!({
        "login": person.session.login,
        "installations": person.session.installations,
        "current": person.account(&app)?.id,
        "installUrl": format!("https://github.com/apps/{slug}/installations/new"),
    })))
}

#[worker::send]
async fn dashboard(
    State(app): State<App>,
    person: SignedIn,
    Query(query): Query<dashboard::Query>,
) -> Result<Response> {
    person.ask(&app, Command::Dashboard { asker: person.asker(), query }).await
}

#[worker::send]
async fn set_areas(State(app): State<App>, person: SignedIn, body: Option<Json<Value>>) -> Result<Response> {
    let areas = body.map(|Json(areas)| areas).unwrap_or_default();
    person.ask(&app, Command::SetAreas { asker: person.asker(), areas }).await
}

#[worker::send]
async fn set_limits(
    State(app): State<App>,
    person: SignedIn,
    body: std::result::Result<Json<Value>, JsonRejection>,
) -> Result<Response> {
    let Json(limits) =
        body.map_err(|rejection| Problem::refused(rejection.status(), "The request is not valid JSON. Send JSON"))?;
    person.ask(&app, Command::SetLimits { asker: person.asker(), limits }).await
}

#[worker::send]
async fn sync(State(app): State<App>, person: SignedIn) -> Result<Response> {
    person.ask(&app, Command::Refresh { asker: person.asker() }).await
}
