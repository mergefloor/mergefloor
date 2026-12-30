//! Claim tokens and login keys. Only their SHA-256 hashes are stored.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use crate::error::Error;

/// Makes 32 random bytes as base64url text. A failure is also logged on the span, so an alert can see it.
#[tracing::instrument(err(Debug))]
fn secret() -> Result<String, Error> {
    let mut bytes = [0_u8; 32];
    getrandom::getrandom(&mut bytes).map_err(Error::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Makes a new claim token. Only the holder keeps it.
///
/// # Errors
///
/// Returns `Error::Random` when the platform gives no random numbers.
pub fn claim_token() -> Result<String, Error> {
    Ok(format!("mfc_{}", secret()?))
}

/// Makes a new login key for one GitHub user id.
///
/// # Errors
///
/// Returns `Error::Random` when the platform gives no random numbers.
pub fn login_key(user: u64) -> Result<String, Error> {
    Ok(format!("mfk_{user}_{}", secret()?))
}

/// The SHA-256 hash of a token or key, in hex.
#[must_use]
pub fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

/// The GitHub user id that a login key names. The secret may contain `_`.
///
/// # Errors
///
/// Returns `Error::LoginKey` for another shape.
pub fn key_user(key: &str) -> Result<u64, Error> {
    let parts = key.strip_prefix("mfk_").and_then(|rest| rest.split_once('_'));
    let Some((user, secret)) = parts else { return Err(Error::LoginKey(None)) };
    if secret.is_empty() || !user.chars().all(|c| c.is_ascii_digit()) {
        return Err(Error::LoginKey(None));
    }
    user.parse().map_err(|source| Error::LoginKey(Some(source)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_user_reads_the_id_before_the_first_underscore_after_prefix() {
        assert_eq!(key_user("mfk_11_ab_cd").unwrap(), 11);
    }

    #[test]
    fn key_user_refuses_other_shapes() {
        assert!(matches!(key_user("mfc_11_abc"), Err(Error::LoginKey(_))));
        assert!(matches!(key_user("mfk_11_"), Err(Error::LoginKey(_))));
        assert!(matches!(key_user("mfk_x_abc"), Err(Error::LoginKey(_))));
        assert!(matches!(key_user("mfk_+11_abc"), Err(Error::LoginKey(_))));
        assert!(matches!(key_user("mfk__abc"), Err(Error::LoginKey(_))));
        assert!(matches!(key_user("mfk_11"), Err(Error::LoginKey(_))));
        assert!(matches!(key_user("mfk_99999999999999999999_abc"), Err(Error::LoginKey(Some(_)))));
    }

    #[test]
    fn hash_is_stable_hex_and_hides_the_secret() {
        let h = hash("mfc_secret");
        assert_eq!(h.len(), 64);
        assert_eq!(h, hash("mfc_secret"));
        assert!(!h.contains("secret"));
    }

    #[test]
    fn generated_values_have_the_prefixes_and_length() {
        let token = claim_token().ok();
        let key = login_key(7).ok();
        assert!(token.as_deref().is_some_and(|t| t.starts_with("mfc_") && t.len() == 4 + 43));
        assert!(key.as_deref().is_some_and(|k| k.starts_with("mfk_7_") && key_user(k).is_ok_and(|id| id == 7)));
    }

    #[test]
    fn a_random_number_failure_keeps_its_source() {
        let err = Error::Random(getrandom::Error::UNSUPPORTED);
        assert!(std::error::Error::source(&err).is_some());
    }
}
