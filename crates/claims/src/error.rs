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
