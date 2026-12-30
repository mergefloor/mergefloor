//! Claim tokens and login keys. Only their SHA-256 hashes are stored.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

/// Makes 32 random bytes as base64url text.
fn secret() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; 32];
    getrandom::getrandom(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Makes a new claim token. Only the holder keeps it.
///
/// # Errors
///
/// Fails when the platform gives no random numbers.
pub fn claim_token() -> Result<String, getrandom::Error> {
    Ok(format!("mfc_{}", secret()?))
}

/// Makes a new login key for one GitHub user id.
///
/// # Errors
///
/// Fails when the platform gives no random numbers.
pub fn login_key(user: u64) -> Result<String, getrandom::Error> {
    Ok(format!("mfk_{user}_{}", secret()?))
}

/// The SHA-256 hash of a token or key, in hex.
#[must_use]
pub fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

/// The GitHub user id that a login key names. The secret may contain `_`.
#[must_use]
pub fn key_user(key: &str) -> Option<u64> {
    let (user, secret) = key.strip_prefix("mfk_")?.split_once('_')?;
    if secret.is_empty() || !user.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    user.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_user_reads_the_id_before_the_first_underscore_after_prefix() {
        assert_eq!(key_user("mfk_11_ab_cd"), Some(11));
    }

    #[test]
    fn key_user_refuses_other_shapes() {
        assert_eq!(key_user("mfc_11_abc"), None);
        assert_eq!(key_user("mfk_11_"), None);
        assert_eq!(key_user("mfk_x_abc"), None);
        assert_eq!(key_user("mfk_+11_abc"), None);
        assert_eq!(key_user("mfk__abc"), None);
        assert_eq!(key_user("mfk_11"), None);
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
        assert!(key.as_deref().is_some_and(|k| k.starts_with("mfk_7_") && key_user(k) == Some(7)));
    }
}
