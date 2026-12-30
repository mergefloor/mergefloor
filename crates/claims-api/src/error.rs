use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::types::Claim;

/// The code of an error answer. Each code has one HTTP status:
///
/// - `bad_input`: 400, the request is not valid.
/// - `unauthorized`: 401, the login key is missing or not valid.
/// - `account_not_allowed`: 403, the service does not serve this account.
/// - `no_push_permission`: 403, the caller cannot push to the repo.
/// - `no_admin_permission`: 403, the caller is not an administrator of the repo.
/// - `not_found`: 404, the pull request, repo or owner does not exist, or the GitHub App does not cover it.
/// - `claim_live`: 409, on a new claim another claim holds the pull request.
/// - `claim_ended`: 409, on a renew the claim of this token ended.
/// - `claim_other`: 409, on a release another claim holds the pull request.
/// - `upstream_failed`: 502, GitHub or the store failed.
#[derive(Serialize, Deserialize, ToSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// 400: the request is not valid.
    BadInput,
    /// 401: the login key is missing or not valid.
    Unauthorized,
    /// 403: the service does not serve this account.
    AccountNotAllowed,
    /// 403: the caller cannot push to the repo.
    NoPushPermission,
    /// 403: the caller is not an administrator of the repo.
    NoAdminPermission,
    /// 404: the pull request, repo or owner does not exist, or the GitHub App does not cover it.
    NotFound,
    /// 409: on a new claim, another claim holds the pull request.
    ClaimLive,
    /// 409: on a renew, the claim of this token ended.
    ClaimEnded,
    /// 409: on a release, another claim holds the pull request.
    ClaimOther,
    /// 502: GitHub or the store failed.
    UpstreamFailed,
}

/// An error answer.
#[derive(Serialize, Deserialize, ToSchema, Debug, Clone, PartialEq)]
pub struct Problem {
    /// The code. A program decides on this value and on the status, not on the message.
    pub code: ErrorCode,
    /// What happened, the cause, and the next step, in words for a person.
    pub message: String,
    /// Left out when there is no claim. It is never `null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub claim: Option<Claim>,
}
