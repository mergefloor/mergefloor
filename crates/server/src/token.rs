use anyhow::{Context, bail};
use tokio::process::Command;

/// Where the GitHub token comes from.
#[derive(Debug)]
pub enum TokenSource {
    Fixed(String),
    /// Asks the `gh` command each time, so a new `gh auth login` needs no restart.
    Gh,
}

impl TokenSource {
    pub fn new(token: Option<String>) -> Self {
        token.filter(|token| !token.is_empty()).map_or(Self::Gh, Self::Fixed)
    }

    pub async fn read(&self) -> anyhow::Result<String> {
        if let Self::Fixed(token) = self {
            return Ok(token.clone());
        }
        let output = Command::new("gh").args(["auth", "token"]).output().await.context("Cannot run gh")?;
        if !output.status.success() {
            bail!("Sign in with `gh auth login`, or set GITHUB_TOKEN");
        }
        Ok(String::from_utf8(output.stdout)?.trim().into())
    }
}
