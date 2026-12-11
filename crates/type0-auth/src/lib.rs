//! Signing & verification for the type0 contract (docs/contract.md §3, §8).
//!
//! - **Identity vouch:** `identifier_hash = hex(HMAC_SHA256(channel_secret, identifier))`.
//! - **Webhook signature:** `sha256=hex(HMAC_SHA256(secret, "{timestamp}.{body}"))`.
//!
//! Verification is constant-time (via `hmac`'s `verify_slice`).

use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Hash an agent password for storage (Argon2id, random per-password salt). Returns the standard
/// PHC string (`$argon2id$...`), which carries its own salt + parameters for verification.
/// Delegates to the shared `zero-auth` crate (0-libs) — identical argon2id defaults.
pub fn hash_password(password: &str) -> Result<String, zero_auth::PasswordError> {
    zero_auth::hash_password(password)
}

/// Constant-time verify of a password against a stored PHC hash. A malformed stored hash verifies
/// as `false` rather than erroring, so a corrupt row can't authenticate. (Shared `zero-auth`.)
pub fn verify_password(password: &str, phc: &str) -> bool {
    zero_auth::verify_password(password, phc)
}

/// Login-shaped verify: pass `Some(hash)` for a found user, `None` for an unknown one. The `None`
/// path still spends argon2 time, closing the timing-enumeration oracle, and returns `false`. Use
/// this in the login path instead of a bare [`verify_password`] guarded by "user found". (Shared
/// `zero-auth`.)
pub fn verify_credential(password: &str, stored: Option<&str>) -> bool {
    zero_auth::verify_credential(password, stored)
}

/// Raw HMAC-SHA256 tag.
fn tag(secret: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(msg);
    mac.finalize().into_bytes().into()
}

/// The host-computed identity hash for a given identifier.
pub fn identifier_hash(channel_secret: &str, identifier: &str) -> String {
    hex::encode(tag(channel_secret.as_bytes(), identifier.as_bytes()))
}

/// Constant-time check of a host-supplied `identifier_hash`.
pub fn verify_identifier(channel_secret: &str, identifier: &str, provided_hash: &str) -> bool {
    let Ok(provided) = hex::decode(provided_hash.trim()) else {
        return false;
    };
    let mut mac = HmacSha256::new_from_slice(channel_secret.as_bytes()).unwrap();
    mac.update(identifier.as_bytes());
    mac.verify_slice(&provided).is_ok()
}

/// The `X-Type0-Signature` header value type0 sends for a webhook body at a timestamp.
pub fn webhook_signature(secret: &str, timestamp: &str, body: &[u8]) -> String {
    let mut signed = Vec::with_capacity(timestamp.len() + 1 + body.len());
    signed.extend_from_slice(timestamp.as_bytes());
    signed.push(b'.');
    signed.extend_from_slice(body);
    format!("sha256={}", hex::encode(tag(secret.as_bytes(), &signed)))
}

/// Verify an inbound `X-Type0-Signature` (`sha256=<hex>`) over `"{timestamp}.{body}"`,
/// constant-time. Callers enforce the timestamp replay window separately.
pub fn verify_webhook(secret: &str, timestamp: &str, body: &[u8], header: &str) -> bool {
    let Some(hexsig) = header.strip_prefix("sha256=") else {
        return false;
    };
    let Ok(provided) = hex::decode(hexsig) else {
        return false;
    };
    let mut signed = Vec::with_capacity(timestamp.len() + 1 + body.len());
    signed.extend_from_slice(timestamp.as_bytes());
    signed.push(b'.');
    signed.extend_from_slice(body);
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(&signed);
    mac.verify_slice(&provided).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_roundtrip() {
        let h = identifier_hash("s3cr3t", "nurse.jane");
        assert!(verify_identifier("s3cr3t", "nurse.jane", &h));
        assert!(!verify_identifier("s3cr3t", "nurse.jane", "deadbeef"));
        assert!(!verify_identifier("wrong", "nurse.jane", &h));
    }

    #[test]
    fn webhook_roundtrip() {
        let body = br#"{"event":"message.created"}"#;
        let sig = webhook_signature("whsec", "1795760516", body);
        assert!(verify_webhook("whsec", "1795760516", body, &sig));
        assert!(!verify_webhook(
            "whsec",
            "1795760516",
            br#"{"event":"evil"}"#,
            &sig
        ));
        assert!(!verify_webhook("whsec", "1795760516", body, "sha256=00"));
        assert!(!verify_webhook("whsec", "1795760516", body, "nope"));
    }

    #[test]
    fn password_hash_roundtrip() {
        let phc = hash_password("corr3ct-horse").unwrap();
        assert!(phc.starts_with("$argon2"));
        assert!(verify_password("corr3ct-horse", &phc));
        assert!(!verify_password("wrong", &phc));
        assert!(!verify_password("corr3ct-horse", "not-a-hash"));
        // Distinct salts ⇒ distinct hashes for the same password.
        assert_ne!(phc, hash_password("corr3ct-horse").unwrap());
    }

    // RFC 4231 test case 2 pins our HMAC-SHA256 to the standard vector.
    #[test]
    fn rfc4231_case2() {
        assert_eq!(
            hex::encode(tag(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
