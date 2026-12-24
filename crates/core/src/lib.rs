//! The calculations of `MergeFloor`. All times are epoch milliseconds.
//!
//! This crate has no network, file or database code, so the local server and
//! the Cloudflare Worker give the same answers.

pub mod error;
pub mod span;

/// A time or a length of time, in milliseconds.
pub type Millis = i64;
