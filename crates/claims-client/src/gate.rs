//! Decides whether a push may pass the proxy.

use std::future::Future;

use crate::error::Reason;

/// The answer of the service for one push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    /// The reason is shown to the user in the git report.
    Refused(Reason),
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
    let reason = match (saved, cause) {
        (None, Unavailable::Down) => Reason::DownUnknown,
        (None, Unavailable::Login) => Reason::LoginUnknown,
        (Some(list), Unavailable::Down) if is_listed(list, repo) => Reason::Down,
        (Some(list), Unavailable::Login) if is_listed(list, repo) => Reason::Login,
        (Some(_), _) => return Verdict::Allowed,
    };
    Verdict::Refused(reason)
}

/// GitHub names ignore case, and the saved list may hold capitals.
fn is_listed(list: &[String], repo: &str) -> bool {
    list.iter().any(|enabled| enabled.eq_ignore_ascii_case(repo))
}

/// Reads `owner/repo` from the first two path parts. Drops a trailing `.git` and lowercases.
///
/// Refuses a path with another leading slash, an owner outside letters, digits, `-` and `_`,
/// or a name that is empty, `.` or `..`, or holds other characters.
#[must_use]
pub fn repo_of(path: &str) -> Option<String> {
    let mut parts = path.strip_prefix('/')?.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    let owner_ok = !owner.is_empty() && owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let name_ok = !name.is_empty()
        && name != "."
        && name != ".."
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    (owner_ok && name_ok).then(|| format!("{owner}/{name}").to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listed_repo_is_refused_when_the_service_cannot_decide() {
        let saved = ["o/r".to_string()];
        assert_eq!(when_down("o/r", Some(&saved), Unavailable::Down), Verdict::Refused(Reason::Down));
    }

    #[test]
    fn a_listed_repo_with_capitals_is_refused_when_the_service_cannot_decide() {
        let saved = ["Owner/Repo".to_string()];
        assert_eq!(when_down("owner/repo", Some(&saved), Unavailable::Down), Verdict::Refused(Reason::Down));
        assert_eq!(when_down("owner/repo", Some(&saved), Unavailable::Login), Verdict::Refused(Reason::Login));
    }

    #[test]
    fn an_unlisted_repo_passes_when_the_service_cannot_decide() {
        let saved = ["o/r".to_string()];
        assert_eq!(when_down("o/other", Some(&saved), Unavailable::Down), Verdict::Allowed);
    }

    #[test]
    fn no_saved_list_refuses_when_the_service_cannot_decide() {
        assert_eq!(when_down("o/r", None, Unavailable::Down), Verdict::Refused(Reason::DownUnknown));
    }

    #[test]
    fn a_listed_repo_with_a_refused_login_gets_the_login_reason() {
        let saved = ["o/r".to_string()];
        assert_eq!(when_down("o/r", Some(&saved), Unavailable::Login), Verdict::Refused(Reason::Login));
    }

    #[test]
    fn no_saved_list_with_a_refused_login_gets_the_unknown_login_reason() {
        assert_eq!(when_down("o/r", None, Unavailable::Login), Verdict::Refused(Reason::LoginUnknown));
    }

    #[test]
    fn repo_is_the_first_two_parts_lowercased_without_git() {
        assert_eq!(repo_of("/Owner/Repo.git/info/refs").as_deref(), Some("owner/repo"));
        assert_eq!(repo_of("/o/r/git-receive-pack").as_deref(), Some("o/r"));
        assert_eq!(repo_of("/o"), None);
    }

    #[test]
    fn a_path_with_a_dot_segment_an_escape_or_a_double_slash_is_refused() {
        for path in ["/./r/info/refs", "/o/../info/refs", "/o/r%65po/info/refs", "//o/r", "o/r", "/o/.git", "/o/.."] {
            assert_eq!(repo_of(path), None, "{path}");
        }
    }
}
