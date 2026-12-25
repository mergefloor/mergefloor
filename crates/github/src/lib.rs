//! Reads GitHub for `MergeFloor`: one client, and the engine that keeps a store up to date.

mod app;
mod client;
mod engine;
mod error;
mod graphql;
mod rest;
mod usage;

pub use app::{Installation, InstallationToken, OAuthApp, Person};
pub use client::{AvailableRepo, GitHub};
pub use engine::{Engine, Next, Pace, Source, Step, SyncState};
pub use error::{Error, Result};
pub use usage::Spent;

use mergefloor_core::Millis;

/// The time now. It also works in a Worker.
#[must_use]
pub fn now() -> Millis {
    jiff::Timestamp::now().as_millisecond()
}
