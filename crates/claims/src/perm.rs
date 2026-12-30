//! What a GitHub answer permits. These parts are pure, so their tests run natively.

use serde_json::Value;

/// True for the permissions that may push.
#[must_use]
pub fn can_push(permission: &str) -> bool {
    matches!(permission, "write" | "maintain" | "admin")
}

/// True for the permissions that may read.
#[must_use]
pub fn can_read(permission: &str) -> bool {
    can_push(permission) || matches!(permission, "read" | "triage")
}

/// True for the only permission that may enable a repo.
#[must_use]
pub fn can_admin(permission: &str) -> bool {
    permission == "admin"
}

/// True when the head of the PR is one of these branches. A branch of a fork is another branch.
#[must_use]
pub fn is_head(pull: &Value, branches: &[&str]) -> bool {
    // A deleted fork has a `null` head repo. Two missing names must not count as equal.
    let head_repo = pull["head"]["repo"]["full_name"].as_str();
    head_repo.is_some()
        && head_repo == pull["base"]["repo"]["full_name"].as_str()
        && pull["head"]["ref"].as_str().is_some_and(|branch| branches.contains(&branch))
}

/// Percent-encodes a query value. Unreserved characters stay.
#[must_use]
pub fn pct(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn pct_keeps_unreserved_and_encodes_the_rest() {
        assert_eq!(pct("a-b_c.d~"), "a-b_c.d~");
        assert_eq!(pct("owner:feat/x"), "owner%3Afeat%2Fx");
    }

    #[test]
    fn push_and_read_permissions() {
        assert!(can_push("write") && can_push("maintain") && can_push("admin"));
        assert!(!can_push("read") && !can_push("none"));
        assert!(can_read("triage") && can_read("read") && !can_read("none"));
        assert!(can_admin("admin") && !can_admin("maintain") && !can_admin("write"));
        for text in ["none", "owner", "Admin", ""] {
            assert!(!can_push(text) && !can_read(text) && !can_admin(text), "{text}");
        }
    }

    #[test]
    fn a_branch_of_a_fork_is_another_branch() {
        let pull = |head: &str| json!({"head": {"ref": "x", "repo": {"full_name": head}}, "base": {"repo": {"full_name": "o/r"}}});
        assert!(is_head(&pull("o/r"), &["a", "x"]));
        assert!(!is_head(&pull("o/r"), &["a"]));
        assert!(!is_head(&pull("fork/r"), &["x"]));
    }

    #[test]
    fn a_deleted_fork_is_not_the_base_repo() {
        let gone = json!({"head": {"ref": "x", "repo": null}, "base": {"repo": null}});
        assert!(!is_head(&gone, &["x"]));
    }
}
