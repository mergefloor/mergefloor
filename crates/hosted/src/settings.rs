//! The settings and secrets of the Worker.

use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use mergefloor_core::Millis;
use mergefloor_github::{OAuthApp, now};
use serde::Serialize;
use worker::Env;

use crate::problem::{Problem, Result};

/// GitHub ends the signed text after this time. It can be 10 minutes at most.
const SIGNED_SECONDS: Millis = 300;
/// The clock of GitHub can be behind.
const CLOCK_SECONDS: Millis = 60;

pub fn text(env: &Env, name: &str) -> Result<String> {
    // A secret and a variable have the same type for the Worker.
    let value = env.var(name).map_err(|_| Problem::failed(format!("{name} is not set")))?;
    Ok(value.to_string())
}

pub fn oauth_app(env: &Env) -> Result<OAuthApp> {
    Ok(OAuthApp { client_id: text(env, "APP_CLIENT_ID")?, client_secret: text(env, "APP_CLIENT_SECRET")? })
}

/// Tells if an account can use the service. `*` opens it to everyone.
pub fn is_allowed(env: &Env, account: &str) -> Result<bool> {
    let allowed = text(env, "ALLOWED_ACCOUNTS")?;
    Ok(allowed.split(',').map(str::trim).any(|name| name == "*" || name.eq_ignore_ascii_case(account)))
}

/// The text that proves to GitHub that this is the app.
pub fn signed_app(env: &Env) -> Result<String> {
    #[derive(Serialize)]
    struct Claims {
        iss: String,
        iat: Millis,
        exp: Millis,
    }
    let seconds = now() / 1000;
    let claims = Claims { iss: text(env, "APP_ID")?, iat: seconds - CLOCK_SECONDS, exp: seconds + SIGNED_SECONDS };
    let key = EncodingKey::from_rsa_pem(text(env, "APP_PRIVATE_KEY")?.as_bytes()).map_err(Problem::failed)?;
    encode(&Header::new(Algorithm::RS256), &claims, &key).map_err(Problem::failed)
}
