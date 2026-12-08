use std::fmt;

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};

#[derive(Debug, Clone)]
pub struct PasswordError(String);

impl fmt::Display for PasswordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PasswordError {}

/// Hash a plaintext password using Argon2id with a random salt (PHC string format).
pub fn hash_password(password: &str) -> Result<String, PasswordError> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    let hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|err| PasswordError(format!("failed to hash password: {}", err)))?;
    Ok(hash.to_string())
}

/// Verify a plaintext password against a stored PHC password hash.
///
/// Any non-PHC or malformed stored value (such as legacy plaintext or MD5 strings)
/// is rejected cleanly without falling back to plaintext comparison.
pub fn verify_password(password: &str, stored_hash: &str) -> bool {
    let parsed_hash = match PasswordHash::new(stored_hash) {
        Ok(hash) => hash,
        Err(_) => return false,
    };

    Argon2::default()
        .verify_password(password.as_bytes(), &parsed_hash)
        .is_ok()
}

pub async fn hash_password_async(password: String) -> Result<String, PasswordError> {
    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|err| PasswordError(format!("password hashing task failed: {}", err)))?
}

pub async fn verify_password_async(
    password: String,
    stored_hash: String,
) -> Result<bool, PasswordError> {
    tokio::task::spawn_blocking(move || verify_password(&password, &stored_hash))
        .await
        .map_err(|err| PasswordError(format!("password verification task failed: {}", err)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_and_verify_roundtrip() {
        let hash1 = hash_password("123456").unwrap();
        let hash2 = hash_password("123456").unwrap();

        assert!(hash1.starts_with("$argon2id$"));
        assert_ne!(hash1, "123456");
        assert_ne!(hash1, hash2);
        assert!(verify_password("123456", &hash1));
        assert!(verify_password("123456", &hash2));
        assert!(!verify_password("wrong-password", &hash1));
    }

    #[test]
    fn reject_non_argon2_and_legacy_values() {
        assert!(!verify_password("123456", "123456"));
        assert!(!verify_password(
            "123456",
            "1aa6b6c0d931121c39670681db7d0ac9privoce"
        ));
        assert!(!verify_password("", "74be16979710d4c4e7c6647856088456"));
        assert!(!verify_password("123456", ""));
    }
}
