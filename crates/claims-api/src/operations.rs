//! The eight operations. Each function exists only to carry its `utoipa` path.
#![allow(dead_code)]

use crate::error::Problem;
use crate::types::{
    Claim, ClaimCreated, ClaimRequest, PushAnswer, PushRequest, Repo, Status, StatusRequest, TokenRequest,
};

#[utoipa::path(post, path = "/v1/claims", operation_id = "claim",
    request_body = ClaimRequest,
    responses(
        (status = 201, description = "Claim created. The token is shown only here.", body = ClaimCreated),
        (status = 400, description = "Invalid request.", body = Problem),
        (status = 401, description = "Missing or invalid login key.", body = Problem),
        (status = 403, description = "The caller has no write access to the pull request.", body = Problem),
        (status = 404, description = "Pull request not found, or the App does not cover it.", body = Problem),
        (status = 409, description = "Another session holds a live claim.", body = Problem),
        (status = 502, description = "GitHub did not answer.", body = Problem)))]
pub fn claim() {}

#[utoipa::path(post, path = "/v1/claims/renew", operation_id = "renew",
    request_body = TokenRequest,
    responses(
        (status = 200, description = "Lease renewed.", body = Claim),
        (status = 400, description = "Invalid request.", body = Problem),
        (status = 401, description = "Missing or invalid login key.", body = Problem),
        (status = 403, description = "The caller has no write access to the pull request.", body = Problem),
        (status = 404, description = "Pull request not found, or the App does not cover it.", body = Problem),
        (status = 409, description = "The claim ended, the token is unknown, or another session holds the claim.", body = Problem),
        (status = 502, description = "GitHub did not answer.", body = Problem)))]
pub fn renew() {}

#[utoipa::path(post, path = "/v1/claims/release", operation_id = "release",
    request_body = TokenRequest,
    responses(
        (status = 204, description = "No live claim remains. Also the answer for an ended claim or an unknown token."),
        (status = 400, description = "Invalid request.", body = Problem),
        (status = 401, description = "Missing or invalid login key.", body = Problem),
        (status = 403, description = "The caller has no write access to the pull request.", body = Problem),
        (status = 404, description = "Pull request not found, or the App does not cover it.", body = Problem),
        (status = 409, description = "Another session holds a live claim.", body = Problem),
        (status = 502, description = "GitHub did not answer.", body = Problem)))]
pub fn release() {}

#[utoipa::path(post, path = "/v1/claims/status", operation_id = "status",
    request_body = StatusRequest,
    responses(
        (status = 200, description = "Who holds the pull request.", body = Status),
        (status = 400, description = "Invalid request.", body = Problem),
        (status = 401, description = "Missing or invalid login key.", body = Problem),
        (status = 403, description = "The caller has no read access to the pull request.", body = Problem),
        (status = 404, description = "Pull request not found, or the App does not cover it.", body = Problem),
        (status = 502, description = "GitHub did not answer.", body = Problem)))]
pub fn status() {}

#[utoipa::path(get, path = "/v1/claims", operation_id = "list_claims",
    params(("owner" = String, Query, description = "GitHub owner to list claims for.")),
    responses(
        (status = 200, description = "Active claims of the owner.", body = [Claim]),
        (status = 400, description = "Invalid request.", body = Problem),
        (status = 401, description = "Missing or invalid login key.", body = Problem),
        (status = 403, description = "The caller has no access to the owner.", body = Problem),
        (status = 404, description = "Owner not found, or the App does not cover it.", body = Problem),
        (status = 502, description = "GitHub did not answer.", body = Problem)))]
pub fn list_claims() {}

#[utoipa::path(post, path = "/v1/pushes/check", operation_id = "check_push",
    request_body = PushRequest,
    responses(
        (status = 200, description = "Whether the push is allowed.", body = PushAnswer),
        (status = 400, description = "Invalid request.", body = Problem),
        (status = 401, description = "Missing or invalid login key.", body = Problem),
        (status = 403, description = "The caller has no write access to the repository.", body = Problem),
        (status = 404, description = "Repository not found, or the App does not cover it.", body = Problem),
        (status = 502, description = "GitHub did not answer.", body = Problem)))]
pub fn check_push() {}

#[utoipa::path(get, path = "/v1/repos", operation_id = "list_repos",
    params(("owner" = Option<String>, Query, description = "Only repositories of this GitHub owner.")),
    responses(
        (status = 200, description = "Repositories and whether claims are enabled.", body = [Repo]),
        (status = 400, description = "Invalid request.", body = Problem),
        (status = 401, description = "Missing or invalid login key.", body = Problem),
        (status = 403, description = "The caller has no access to the owner.", body = Problem),
        (status = 404, description = "Owner not found, or the App does not cover it.", body = Problem),
        (status = 502, description = "GitHub did not answer.", body = Problem)))]
pub fn list_repos() {}

#[utoipa::path(put, path = "/v1/repos", operation_id = "set_repo",
    request_body = Repo,
    responses(
        (status = 200, description = "Repository updated.", body = Repo),
        (status = 400, description = "Invalid request.", body = Problem),
        (status = 401, description = "Missing or invalid login key.", body = Problem),
        (status = 403, description = "The caller is not an administrator.", body = Problem),
        (status = 404, description = "Repository not found, or the App does not cover it.", body = Problem),
        (status = 502, description = "GitHub did not answer.", body = Problem)))]
pub fn set_repo() {}
