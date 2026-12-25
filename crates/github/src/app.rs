//! Requests as the GitHub App, or as a person who signed in to it.

use jiff::Timestamp;
use mergefloor_core::{Millis, quota::Way};
use reqwest::{Method, RequestBuilder, header};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;

use crate::{AvailableRepo, GitHub, Result, graphql::message_of, now};

const SIGN_IN: &str = "https://github.com/login/oauth/access_token";

/// The sign-in part of a GitHub App.
#[derive(Debug, Clone)]
pub struct OAuthApp {
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: u64,
    pub login: String,
}

/// An account that installed the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installation {
    pub id: u64,
    pub account: String,
}

/// A token for one installation. GitHub ends it after one hour.
#[derive(Debug, Clone)]
pub struct InstallationToken {
    pub token: String,
    pub expires_at: Millis,
}

impl GitHub {
    async fn send<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        let response = request.send().await?;
        let (status, headers) = (response.status(), response.headers().clone());
        let body = response.text().await?;
        if !status.is_success() {
            return Err(self.usage().refused(Way::Rest, (status, &headers), message_of(&body), false, now()));
        }
        Ok(serde_json::from_str(&body)?)
    }

    /// Asks for a token of an installation. The token of this client must be the signed text of the app.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request. The status 404 means that the app is not installed any more.
    pub async fn installation_token(&self, installation: u64) -> Result<InstallationToken> {
        #[derive(Deserialize)]
        struct Answer {
            token: String,
            expires_at: Timestamp,
        }
        let path = format!("/app/installations/{installation}/access_tokens");
        let answer: Answer = self.send(self.post(&path)).await?;
        Ok(InstallationToken { token: answer.token, expires_at: answer.expires_at.as_millisecond() })
    }

    /// The person who owns the token.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn person(&self) -> Result<Person> {
        self.send(self.request(Method::GET, "/user")).await
    }

    /// The installations that the person can see.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn installations(&self) -> Result<Vec<Installation>> {
        #[derive(Deserialize)]
        struct Node {
            id: u64,
            account: Account,
        }
        #[derive(Deserialize)]
        struct Account {
            login: String,
        }
        #[derive(Deserialize)]
        struct Answer {
            installations: Vec<Node>,
        }
        let found = self.pages("/user/installations", |answer: Answer| answer.installations).await?;
        Ok(found.into_iter().map(|node| Installation { id: node.id, account: node.account.login }).collect())
    }

    /// The names of the repos of an installation that the person can see.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request, for example because the person has no access.
    pub async fn visible_repos(&self, installation: u64) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Named {
            full_name: String,
        }
        #[derive(Deserialize)]
        struct Answer {
            repositories: Vec<Named>,
        }
        let path = format!("/user/installations/{installation}/repositories");
        let found = self.pages(&path, |answer: Answer| answer.repositories).await?;
        Ok(found.into_iter().map(|repo| repo.full_name).collect())
    }

    /// All repos of the installation that owns the token.
    ///
    /// # Errors
    ///
    /// When GitHub refuses the request.
    pub async fn installed_repos(&self) -> Result<Vec<AvailableRepo>> {
        self.rest_installed_repos().await
    }

    /// Exchanges the code of a sign-in for a token of the person. None when GitHub refuses the code.
    ///
    /// # Errors
    ///
    /// When GitHub does not answer.
    pub async fn sign_in(&self, app: &OAuthApp, code: &str, redirect: &str, verifier: &str) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Answer {
            access_token: Option<String>,
        }
        let request = self.http().post(SIGN_IN).header(header::ACCEPT, "application/json").json(&json!({
            "client_id": app.client_id,
            "client_secret": app.client_secret,
            "code": code,
            "redirect_uri": redirect,
            "code_verifier": verifier,
        }));
        let answer: Answer = self.send(request.header(header::USER_AGENT, "mergefloor")).await?;
        Ok(answer.access_token)
    }

    /// Ends the token of a person.
    ///
    /// # Errors
    ///
    /// When GitHub does not answer. The token then ends by itself after 8 hours.
    pub async fn end_token(&self, app: &OAuthApp, token: &str) -> Result<()> {
        let url = format!("{}/applications/{}/token", self.api(), app.client_id);
        let request = self.http().delete(url).basic_auth(&app.client_id, Some(&app.client_secret));
        let request = request.header(header::USER_AGENT, "mergefloor").json(&json!({ "access_token": token }));
        request.send().await?.error_for_status()?;
        Ok(())
    }
}
