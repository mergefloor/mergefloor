//! The events that GitHub sends.

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;

use crate::{
    command::{Change, Command},
    pages::App,
    problem::{Problem, Result},
    settings::{is_allowed, text},
};

#[derive(Debug, Deserialize)]
struct Account {
    login: String,
}

#[derive(Debug, Deserialize)]
struct Installed {
    id: u64,
    account: Option<Account>,
}

#[derive(Debug, Deserialize)]
struct Repository {
    full_name: String,
    owner: Account,
}

#[derive(Debug, Deserialize)]
struct Payload {
    action: Option<String>,
    installation: Option<Installed>,
    repository: Option<Repository>,
}

/// Checks that GitHub signed the exact body. The comparison always takes the same time.
fn is_signed(body: &[u8], signature: &str, secret: &str) -> bool {
    let signature = signature.strip_prefix("sha256=").and_then(|text| hex::decode(text).ok());
    let mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes());
    let (Some(signature), Ok(mac)) = (signature, mac) else { return false };
    mac.chain_update(body).verify_slice(&signature).is_ok()
}

#[worker::send]
pub async fn receive(State(app): State<App>, headers: HeaderMap, body: Bytes) -> Result<StatusCode> {
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default();
    if !is_signed(&body, header("x-hub-signature-256"), &text(&app.env, "APP_WEBHOOK_SECRET")?) {
        return Err(Problem::refused(StatusCode::UNAUTHORIZED, "Bad signature"));
    }
    let event = header("x-github-event");
    let payload: Payload = serde_json::from_slice(&body)?;
    let Some(installation) = payload.installation else { return Ok(StatusCode::NO_CONTENT) };
    // A removal always works, also for an account that is not allowed any more.
    if event == "installation" && payload.action.as_deref() == Some("deleted") {
        Command::Wipe.run(&app.env, installation.id).await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    let owner = installation.account.as_ref().or(payload.repository.as_ref().map(|repo| &repo.owner));
    let Some(account) = owner.map(|owner| owner.login.clone()) else { return Ok(StatusCode::NO_CONTENT) };
    if !is_allowed(&app.env, &account)? {
        return Ok(StatusCode::NO_CONTENT);
    }
    let change = match event {
        "installation" | "installation_repositories" => {
            Command::Begin { installation: installation.id, account }.run(&app.env, installation.id).await?;
            Change { repos: true, repo: None }
        }
        "pull_request" | "pull_request_review" => {
            Change { repo: payload.repository.map(|repo| repo.full_name), repos: false }
        }
        "check_suite" | "status" => Change::default(),
        _ => return Ok(StatusCode::NO_CONTENT),
    };
    Command::Change(change).run(&app.env, installation.id).await?;
    Ok(StatusCode::NO_CONTENT)
}
