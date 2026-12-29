//! Decides whether a push may pass the proxy.

use std::future::Future;

/// The answer of the service for one push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    /// The reason is shown to the user in the git report.
    Refused(String),
}

/// The service cannot decide: a network error, a timeout, a 5xx answer, or a 401 answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// Any other failure of the service.
    Down,
    /// The login key was refused. The user must run `mergefloor login`.
    Login,
}

/// The service side of the gate. The proxy tests use a fake.
pub trait Claims: Send + Sync + 'static {
    /// Asks the service about one push. `token` is the claim token, if the client sent one.
    fn check(
        &self,
        repo: &str,
        refs: &[String],
        token: Option<&str>,
    ) -> impl Future<Output = Result<Verdict, Unavailable>> + Send;

    /// Lists the repos enabled for the gate that the person can read.
    fn enabled(&self) -> impl Future<Output = Result<Vec<String>, Unavailable>> + Send;
}

/// The verdict when the service cannot decide.
///
/// `saved` is the list of enabled repos saved at the last good refresh. `None` means no list was ever saved.
#[must_use]
pub fn when_down(repo: &str, saved: Option<&[String]>, cause: Unavailable) -> Verdict {
    let why = match cause {
        Unavailable::Down => "the claim service cannot decide",
        Unavailable::Login => "not logged in, run `mergefloor login`",
    };
    match saved {
        None => Verdict::Refused(format!("{why}, and no saved repo list exists")),
        Some(list) if list.iter().any(|enabled| enabled == repo) => {
            Verdict::Refused(format!("{why}, and this repo is enabled"))
        }
        Some(_) => Verdict::Allowed,
    }
}

/// Reads `owner/repo` from the first two path parts. Drops a trailing `.git` and lowercases.
#[must_use]
pub fn repo_of(path: &str) -> Option<String> {
    let mut parts = path.trim_start_matches('/').split('/');
    let owner = parts.next().filter(|p| !p.is_empty())?;
    let name = parts.next().filter(|p| !p.is_empty())?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    Some(format!("{owner}/{name}").to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listed_repo_is_refused_when_the_service_cannot_decide() {
        let saved = ["o/r".to_string()];
        assert!(matches!(when_down("o/r", Some(&saved), Unavailable::Down), Verdict::Refused(_)));
    }

    #[test]
    fn an_unlisted_repo_passes_when_the_service_cannot_decide() {
        let saved = ["o/r".to_string()];
        assert_eq!(when_down("o/other", Some(&saved), Unavailable::Down), Verdict::Allowed);
    }

    #[test]
    fn no_saved_list_refuses_when_the_service_cannot_decide() {
        assert!(matches!(when_down("o/r", None, Unavailable::Down), Verdict::Refused(_)));
    }

    #[test]
    fn a_login_refusal_names_the_login_command() {
        let Verdict::Refused(reason) = when_down("o/r", None, Unavailable::Login) else { panic!("refused expected") };
        assert!(reason.contains("mergefloor login"));
    }

    #[test]
    fn repo_is_the_first_two_parts_lowercased_without_git() {
        assert_eq!(repo_of("/Owner/Repo.git/info/refs").as_deref(), Some("owner/repo"));
        assert_eq!(repo_of("/o/r/git-receive-pack").as_deref(), Some("o/r"));
        assert_eq!(repo_of("/o"), None);
    }
}
