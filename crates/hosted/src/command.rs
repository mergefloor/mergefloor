//! What the Worker asks from the Durable Object of an installation.

use mergefloor_core::dashboard::Query;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use worker::{Env, Method, Request, RequestInit, Response};

use crate::problem::{Problem, Result};

/// The person who asks. The object asks GitHub what this person can see.
#[derive(Debug, Serialize, Deserialize)]
pub struct Asker {
    pub user: u64,
    pub token: String,
}

/// What a webhook tells. The next step finds the change at GitHub,
/// so the content of a webhook is never used as data.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    /// The repos of the installation changed.
    pub repos: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum Command {
    /// Starts the first read. A second call changes nothing.
    Begin {
        installation: u64,
        account: String,
    },
    Dashboard {
        asker: Asker,
        query: Query,
    },
    SetAreas {
        asker: Asker,
        areas: Value,
    },
    SetLimits {
        asker: Asker,
        limits: Value,
    },
    /// Reads the repo list and all changes now.
    Refresh {
        asker: Asker,
    },
    /// Forgets what a person could see, so a copy of an old cookie gets nothing.
    Forget {
        user: u64,
    },
    Change(Change),
    /// Deletes all data.
    Wipe,
    /// Tells how many rows are stored, and how many the object used today. The tests need it.
    Rows,
}

impl Command {
    /// Sends the command to the object of an installation. The answer has a JSON body.
    pub async fn send(&self, env: &Env, installation: u64) -> Result<Response> {
        let object = env.durable_object("ACCOUNTS")?.id_from_name(&installation.to_string())?.get_stub()?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post).with_body(Some(serde_json::to_string(self)?.into()));
        Ok(object.fetch_with_request(Request::new_with_init("https://account/", &init)?).await?)
    }

    /// Sends a command that has no answer for the person.
    pub async fn run(&self, env: &Env, installation: u64) -> Result<()> {
        let mut answer = self.send(env, installation).await?;
        if answer.status_code() >= 400 {
            return Err(Problem::failed(answer.text().await?));
        }
        Ok(())
    }
}
