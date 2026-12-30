//! Reads the PR URLs and repo names that the API takes. Owners and repos are lower case.

/// A pull request, as the URL names it. The owner and repo are lower case.
#[derive(Debug, PartialEq, Eq)]
pub struct PrUrl {
    pub owner: String,
    pub repo: String,
    pub number: i64,
}

impl PrUrl {
    /// The canonical URL. It is the key of a claim.
    #[must_use]
    pub fn canonical(&self) -> String {
        format!("https://github.com/{}/{}/pull/{}", self.owner, self.repo, self.number)
    }
}

/// Reads `https://github.com/{owner}/{repo}/pull/{n}`. Other shapes give `None`.
#[must_use]
pub fn parse_pr(url: &str) -> Option<PrUrl> {
    let path = url.strip_prefix("https://github.com/")?;
    let mut parts = path.split('/');
    let (owner, repo, pull, number, end) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?, parts.next());
    if pull != "pull" || end.is_some() || !is_owner(owner) || !is_repo(repo) {
        return None;
    }
    if !number.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let number: i64 = number.parse().ok().filter(|n| *n > 0)?;
    Some(PrUrl { owner: owner.to_lowercase(), repo: repo.to_lowercase(), number })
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
        let pr = parse_pr("https://github.com/Test-Org/App/pull/12").map(|p| p.canonical());
        assert_eq!(pr.as_deref(), Some("https://github.com/test-org/app/pull/12"));
    }

    #[test]
    fn one_pr_has_one_key() {
        let key = |url| parse_pr(url).map(|p| p.canonical());
        assert_eq!(key("https://github.com/a/b/pull/007"), key("https://github.com/A/B/pull/7"));
        assert!(key("https://github.com/a/b/pull/7").is_some());
    }

    #[test]
    fn refuses_other_pr_shapes() {
        assert_eq!(parse_pr("http://github.com/a/b/pull/1"), None);
        assert_eq!(parse_pr("https://github.com/a/b/issues/1"), None);
        assert_eq!(parse_pr("https://github.com/a/b/pull/0"), None);
        assert_eq!(parse_pr("https://github.com/a/b/pull/x"), None);
        assert_eq!(parse_pr("https://github.com/a/b/pull/+7"), None);
        assert_eq!(parse_pr("https://github.com/a/b/pull/"), None);
        assert_eq!(parse_pr("https://github.com/a/b/pull/1/files"), None);
        assert_eq!(parse_pr("https://github.com//b/pull/1"), None);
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
            assert_eq!(parse_pr(&format!("https://github.com/org/{bad}/pull/1")), None, "PR repo {bad}");
            assert_eq!(parse_pr(&format!("https://github.com/{bad}/app/pull/1")), None, "PR owner {bad}");
        }
        assert_eq!(parse_repo("a.b/app"), None);
        assert!(parse_repo("org/.github").is_some());
        assert!(parse_repo("dev_corp/a..b").is_some());
    }
}
