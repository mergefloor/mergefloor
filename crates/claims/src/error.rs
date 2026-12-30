//! The errors of the claim rules. Each text says what is wrong and what to do.

/// A stored time that the rules cannot write as a date. The claim is not shown.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "A stored time of {ms} milliseconds is outside the range of a date, so the claim cannot be shown. The claim record is damaged. Release the claim, then claim the pull request again."
    )]
    Time {
        ms: i64,
        #[source]
        source: jiff::Error,
    },
}
