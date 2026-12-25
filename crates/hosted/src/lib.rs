//! The hosted version of `MergeFloor`. The Worker signs people in with GitHub,
//! and sends each request to the Durable Object of one installation.

mod account;
mod command;
mod pages;
mod problem;
mod retired;
mod session;
mod settings;
mod webhook;

use axum::{body::Body, http::Response};
use tower_service::Service;
use worker::{Context, Env, HttpRequest, event};

pub use account::AccountData;
pub use retired::Account;

#[event(fetch)]
async fn fetch(request: HttpRequest, env: Env, _context: Context) -> worker::Result<Response<Body>> {
    Ok(pages::router(env)?.call(request).await?)
}
