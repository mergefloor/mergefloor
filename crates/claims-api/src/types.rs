use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// A claim on one pull request.
#[derive(Serialize, Deserialize, ToSchema, Debug, Clone, PartialEq)]
pub struct Claim {
    pub pr: String,
    pub repo: String,
    pub number: u64,
    pub branch: String,
    /// Free text of the caller. The service does not verify it. An agent uses the form `<owner>'s Agent`.
    pub holder: String,
    #[schema(format = DateTime)]
    pub claimed_at: String,
    #[schema(format = DateTime)]
    pub expires_at: String,
    #[schema(format = DateTime)]
    pub ends_at_latest: String,
}

/// A new claim and its token. The token is returned only here.
// No `Debug`: a log must never print the token.
#[derive(Serialize, Deserialize, ToSchema, Clone, PartialEq)]
pub struct ClaimCreated {
    pub claim: Claim,
    pub token: String,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone, PartialEq)]
pub struct ClaimRequest {
    pub pr: String,
    /// Free text of the caller. The service does not verify it. An agent uses the form `<owner>'s Agent`.
    #[schema(min_length = 1, max_length = 100)]
    pub holder: String,
}

#[derive(Serialize, Deserialize, ToSchema, Clone, PartialEq)]
pub struct TokenRequest {
    pub pr: String,
    pub token: String,
}

#[derive(Serialize, Deserialize, ToSchema, Clone, PartialEq)]
pub struct StatusRequest {
    pub pr: String,
    pub token: Option<String>,
}

/// Who holds a pull request.
#[derive(Serialize, Deserialize, ToSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ClaimState {
    Mine,
    Other,
    None,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone, PartialEq)]
pub struct Status {
    pub state: ClaimState,
    /// Left out when there is no claim. It is never `null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub claim: Option<Claim>,
}

#[derive(Serialize, Deserialize, ToSchema, Clone, PartialEq)]
pub struct PushRequest {
    pub repo: String,
    pub refs: Vec<String>,
    pub token: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone, PartialEq)]
pub struct PushAnswer {
    pub allowed: bool,
    pub reason: Option<String>,
    /// Left out when there is no claim. It is never `null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub claim: Option<Claim>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone, PartialEq)]
pub struct Repo {
    pub repo: String,
    pub enabled: bool,
}
