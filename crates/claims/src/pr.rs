//! Reads the PR URLs and repo names that the API takes. Owners and repos are lower case.

use crate::error::Error;

/// A pull request, as the URL names it. The owner and repo are lower case.
#[derive(Debug, PartialEq, Eq)]
pub struct PrUrl {
    pub owner: String,
    pub repo: String,
    pub number: u64,
}

impl PrUrl {
    /// The canonical URL. It is the key of a claim.
    #[must_use]
    pub fn canonical(&self) -> String {
        format!("https://github.com/{}/{}/pull/{}", self.owner, self.repo, self.number)
    }
}

/// Reads `https://github.com/{owner}/{repo}/pull/{n}`.
///
/// # Errors
///
/// Returns `Error::PrUrl` for another shape.
pub fn parse_pr(url: &str) -> Result<PrUrl, Error> {
    let bad = |source| Error::PrUrl(source).logged();
    let parts: Vec<&str> = url.strip_prefix("https://github.com/").unwrap_or_default().split('/').collect();
    let [owner, repo, "pull", number] = parts[..] else { return Err(bad(None)) };
    if !is_owner(owner) || !is_repo(repo) || !number.chars().all(|c| c.is_ascii_digit()) {
        return Err(bad(None));
    }
    let number: u64 = number.parse().map_err(|source| bad(Some(source)))?;
    if number == 0 {
        return Err(bad(None));
    }
    Ok(PrUrl { owner: owner.to_lowercase(), repo: repo.to_lowercase(), number })
}

/// Reads `owner/repo`, lower case. Other shapes give `None`.
#[must_use]
pub fn parse_repo(name: &str) -> Option<(String, String)> {
    let (owner, repo) = name.split_once('/')?;
    if !is_owner(owner) || !is_repo(repo) {
        return None;
    }
    Some((owner.to_lowercase(), repo.to_lowercase()))
}

/// An owner has letters, digits and `-`. A managed user also has `_`.
#[must_use]
pub fn is_owner(part: &str) -> bool {
    !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// A repo can also have `.`. The names `.` and `..` would change the path of a GitHub call.
fn is_repo(part: &str) -> bool {
    !matches!(part, "." | "..") && is_owner(&part.replace('.', "-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_pr_url_and_lowers_the_names() {
        let pr = parse_pr("https://github.com/Test-Org/App/pull/12").unwrap();
        assert_eq!(pr.canonical(), "https://github.com/test-org/app/pull/12");
    }

    #[test]
    fn one_pr_has_one_key() {
        let key = |url| parse_pr(url).unwrap().canonical();
        assert_eq!(key("https://github.com/a/b/pull/007"), key("https://github.com/A/B/pull/7"));
    }

    #[test]
    fn refuses_other_pr_shapes() {
        assert!(matches!(parse_pr("http://github.com/a/b/pull/1"), Err(Error::PrUrl(_))));
        assert!(matches!(parse_pr("https://github.com/a/b/issues/1"), Err(Error::PrUrl(_))));
        assert!(matches!(parse_pr("https://github.com/a/b/pull/0"), Err(Error::PrUrl(_))));
        assert!(matches!(parse_pr("https://github.com/a/b/pull/x"), Err(Error::PrUrl(_))));
        assert!(matches!(parse_pr("https://github.com/a/b/pull/+7"), Err(Error::PrUrl(_))));
        assert!(matches!(parse_pr("https://github.com/a/b/pull/"), Err(Error::PrUrl(_))));
        assert!(matches!(parse_pr("https://github.com/a/b/pull/1/files"), Err(Error::PrUrl(_))));
        assert!(matches!(parse_pr("https://github.com//b/pull/1"), Err(Error::PrUrl(_))));
    }

    #[test]
    fn a_number_that_is_too_large_keeps_its_source() {
        let pr = parse_pr("https://github.com/a/b/pull/99999999999999999999");
        assert!(matches!(pr, Err(Error::PrUrl(Some(_)))));
    }

    #[test]
    fn reads_repo_names() {
        assert_eq!(parse_repo("Test-Org/App.js"), Some(("test-org".into(), "app.js".into())));
        assert_eq!(parse_repo("a/b/c"), None);
        assert_eq!(parse_repo("ab"), None);
        assert_eq!(parse_repo("a/"), None);
    }

    #[test]
    fn refuses_names_that_would_change_a_github_path() {
        for bad in [".", "..", "a?b", "a#b", "a%2fb", "a b", "a\\b", "é"] {
            assert_eq!(parse_repo(&format!("{bad}/app")), None, "owner {bad}");
            assert_eq!(parse_repo(&format!("org/{bad}")), None, "repo {bad}");
            assert!(parse_pr(&format!("https://github.com/org/{bad}/pull/1")).is_err(), "PR repo {bad}");
            assert!(parse_pr(&format!("https://github.com/{bad}/app/pull/1")).is_err(), "PR owner {bad}");
        }
        assert_eq!(parse_repo("a.b/app"), None);
        assert!(parse_repo("org/.github").is_some());
        assert!(parse_repo("dev_corp/a..b").is_some());
    }
}
