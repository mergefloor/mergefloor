//! The session is one encrypted cookie, so the server does not have to store who signed in.

use axum_extra::extract::{
    PrivateCookieJar,
    cookie::{Cookie, Key, SameSite},
};
use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use mergefloor_core::Millis;
use mergefloor_github::{Installation, now};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use worker::Env;

use crate::{
    problem::{Problem, Result},
    settings::text,
};

const SECRET_BYTES: usize = 32;

/// A cookie of this app. The browser sends it only to this host, only with HTTPS, and hides it from scripts.
pub struct CookieKind {
    pub name: &'static str,
    pub seconds: i64,
}

/// GitHub ends the token of a person after 8 hours, so the session ends with it.
pub const SESSION: CookieKind = CookieKind { name: "__Host-session", seconds: 8 * 3600 };
pub const LOGIN: CookieKind = CookieKind { name: "__Host-login", seconds: 600 };
/// The account that the person looks at. It has no secret, and the server checks it again.
pub const ACCOUNT: CookieKind = CookieKind { name: "__Host-account", seconds: 365 * 86400 };

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub user: u64,
    pub login: String,
    /// The GitHub token of the person. It never leaves the cookie without encryption.
    pub token: String,
    pub installations: Vec<Installation>,
}

/// What the app must know when the person comes back from GitHub.
#[derive(Debug, Serialize, Deserialize)]
pub struct Login {
    pub state: String,
    pub verifier: String,
}

/// The browser can keep a cookie for too long, so the end is also inside.
#[derive(Serialize, Deserialize)]
struct Sealed<T> {
    ends_at: Millis,
    data: T,
}

pub fn key(env: &Env) -> Result<Key> {
    let secret = BASE64_URL_SAFE_NO_PAD.decode(text(env, "SESSION_SECRET")?).map_err(Problem::failed)?;
    if secret.len() != SECRET_BYTES {
        return Err(Problem::failed("SESSION_SECRET must have 32 bytes"));
    }
    Ok(Key::derive_from(&secret))
}

impl CookieKind {
    pub fn cookie(&self, value: String) -> Cookie<'static> {
        let mut cookie = self.empty();
        cookie.set_value(value);
        cookie.set_max_age(time::Duration::seconds(self.seconds));
        cookie
    }

    /// The cookie without a value, to remove it.
    pub fn empty(&self) -> Cookie<'static> {
        Cookie::build(self.name).path("/").secure(true).http_only(true).same_site(SameSite::Lax).build()
    }

    pub fn seal(&self, jar: PrivateCookieJar, data: &impl Serialize) -> Result<PrivateCookieJar> {
        self.seal_until(jar, data, now() + self.seconds * 1000)
    }

    /// Seals with an end that the caller gives, so a new copy never lives longer than the first one.
    pub fn seal_until(
        &self,
        jar: PrivateCookieJar,
        data: &impl Serialize,
        ends_at: Millis,
    ) -> Result<PrivateCookieJar> {
        let mut cookie = self.cookie(serde_json::to_string(&Sealed { ends_at, data })?);
        cookie.set_max_age(time::Duration::milliseconds((ends_at - now()).max(0)));
        Ok(jar.add(cookie))
    }

    /// None when the cookie is missing, old, or changed by someone.
    pub fn open<T: DeserializeOwned>(&self, jar: &PrivateCookieJar) -> Option<T> {
        self.open_until(jar).map(|(data, _)| data)
    }

    /// The same as `open`, with the end of the cookie.
    pub fn open_until<T: DeserializeOwned>(&self, jar: &PrivateCookieJar) -> Option<(T, Millis)> {
        let sealed: Sealed<T> = serde_json::from_str(jar.get(self.name)?.value()).ok()?;
        (sealed.ends_at > now()).then_some((sealed.data, sealed.ends_at))
    }
}
