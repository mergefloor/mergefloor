//! The `MergeFloor` server for one computer or one company. The page and the database engine are in the binary.

mod api;
mod database;
mod demo;
mod legacy;
mod page;
mod problem;
mod runner;
mod token;

use std::{net::IpAddr, path::PathBuf, sync::Arc};

use anyhow::Context;
use clap::Parser;
use mergefloor_github::{Engine, GitHub, Pace};
use tokio::net::TcpListener;
use tracing::info;

use crate::{database::Database, runner::Runner, token::TokenSource};

/// See the pace of your software factory, and what blocks it.
#[derive(Debug, Parser)]
#[command(version)]
struct Options {
    #[arg(long, env, default_value_t = 4870)]
    port: u16,
    /// The page has no login. Use another address only behind a proxy with a login, or in a container.
    #[arg(long, env, default_value = "127.0.0.1")]
    host: IpAddr,
    /// The database file.
    #[arg(long, env)]
    db_path: Option<PathBuf>,
    /// More host names, for a proxy with a login.
    #[arg(long, env, value_delimiter = ',')]
    allowed_hosts: Vec<String>,
    /// The shortest time between two checks while someone looks at the live view.
    #[arg(long, env, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..))]
    live_seconds: u32,
    /// The most GitHub points per hour for these checks.
    #[arg(long, env, default_value_t = 600, value_parser = clap::value_parser!(u32).range(1..))]
    hourly_budget: u32,
    /// Shows invented data. It uses no token, no network and no database file.
    #[arg(long)]
    demo: bool,
    /// The GitHub token. Without it, the app asks the `gh` command.
    #[arg(long, env, hide_env_values = true)]
    github_token: Option<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_ansi(false).init();
    let options = Options::parse();
    let listener = TcpListener::bind((options.host, options.port)).await.context("Cannot open the port")?;
    let hosts = ["localhost", "127.0.0.1"].map(String::from).into_iter().chain(options.allowed_hosts).collect();
    info!("MergeFloor: http://localhost:{}", options.port);
    if options.demo {
        let runner = Runner::new(demo::engine(), Database::in_memory()?, TokenSource::Fixed("demo".into()), 30, 600);
        let server = axum::serve(listener, api::router(Arc::new(runner), hosts));
        return tokio::select! {
            result = server => result.context("The server stopped"),
            result = stop_signal() => result,
        };
    }
    let path = match options.db_path {
        Some(path) => path,
        None => database::default_path(&std::env::home_dir().context("This user has no home folder")?),
    };
    let (database, store) = Database::open(&path).with_context(|| format!("Cannot open {}", path.display()))?;
    let engine = Engine::new(GitHub::default(), store, Pace::SERVER);
    let token = TokenSource::new(options.github_token);
    let runner = Arc::new(Runner::new(engine, database, token, options.live_seconds, options.hourly_budget));
    let server = axum::serve(listener, api::router(runner.clone(), hosts));
    tokio::select! {
        result = server => result.context("The server stopped"),
        error = runner.run() => Err(error),
        result = stop_signal() => result,
    }
}

/// Waits for Ctrl+C, or for the signal that Docker and launchd send.
async fn stop_signal() -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}
