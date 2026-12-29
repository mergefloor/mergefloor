//! The calculations of `MergeFloor`. All times are epoch milliseconds.
//!
//! This crate has no network, file or database code, so the local server and
//! the Cloudflare Worker give the same answers.

pub mod dashboard;
pub mod error;
pub mod limits;
pub mod path;
pub mod pull_request;
pub mod quota;
pub mod repos;
pub mod span;
pub mod stats;
pub mod store;

/// A time or a length of time, in milliseconds.
pub type Millis = i64;
