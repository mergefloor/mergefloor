//! The errors of the claim rules. Each text says what is wrong and what to do.

use std::num::ParseIntError;

/// Each way that a claim rule can fail.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A stored time that the rules cannot write as a date. The claim is not shown.
    #[error(
        "The saved time of this claim is damaged, so the claim cannot be shown. If you hold the claim, release it, then claim the pull request again. If another session holds it, ask that session to release it."
    )]
    Time {
        ms: i64,
        #[source]
        source: jiff::Error,
    },
    /// The platform gave no random numbers, so there is no new token or key.
    #[error("The service could not make a new secret, so it gave you no token or key. Try again in a minute.")]
    Random(#[source] getrandom::Error),
    /// The text is not the URL of a GitHub pull request. A number that is too large gives the source.
    #[error("This is not the URL of a GitHub pull request. Use a URL such as https://github.com/owner/repo/pull/1.")]
    PrUrl(#[source] Option<ParseIntError>),
    /// The text is not a login key. The key itself is never in the error.
    #[error("The login key of MergeFloor Claims is not valid. Run `mergefloor login`.")]
    LoginKey(#[source] Option<ParseIntError>),
}

impl Error {
    /// Logs the failure once, where it starts, and gives it back. Each function of this crate that
    /// makes an `Error` calls this. A wrong text from a user is a warning. The other failures are errors.
    pub(crate) fn logged(self) -> Self {
        match &self {
            Self::Time { .. } | Self::Random(_) => tracing::error!(error = ?self, "claim rule failed"),
            Self::PrUrl(_) | Self::LoginKey(_) => tracing::warn!(error = ?self, "claim input refused"),
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use crate::{lease::stamp, pr::parse_pr, token::key_user};

    #[test]
    fn each_failure_is_logged_once_without_the_input() {
        let file = std::env::temp_dir().join(format!("mergefloor-claims-log-{}", std::process::id()));
        let log = std::fs::File::create(&file).unwrap();
        let subscriber = tracing_subscriber::fmt().with_ansi(false).with_writer(log).finish();
        tracing::subscriber::with_default(subscriber, || {
            stamp(i64::MAX).unwrap_err();
            parse_pr("https://example.com/hidden").unwrap_err();
            key_user("mfk_x_hidden").unwrap_err();
        });
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines[0].contains("ERROR") && lines[0].contains("ms: 9223372036854775807"), "{text}");
        assert!(lines[1].contains("WARN") && lines[1].contains("PrUrl"), "{text}");
        assert!(lines[2].contains("WARN") && lines[2].contains("LoginKey"), "{text}");
        assert!(!text.contains("hidden"), "{text}");
    }
}
