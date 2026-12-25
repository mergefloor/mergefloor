//! Reads GitHub for `MergeFloor`: the client for the GraphQL and REST APIs.

mod app;
mod client;
mod error;
mod graphql;
mod rest;
mod usage;

pub use app::{Installation, InstallationToken, OAuthApp, Person};
pub use client::{AvailableRepo, GitHub};
pub use error::{Error, Result};
pub use usage::Spent;

use mergefloor_core::Millis;

/// The time now. It also works in a Worker.
#[must_use]
pub fn now() -> Millis {
    jiff::Timestamp::now().as_millisecond()
}
