//! Argon2id password hashing. Hashing is deliberately slow, so it runs on the blocking
//! thread pool. Plaintext passwords are never stored or logged.

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::Argon2;

use crate::{StoreError, StoreResult};

/// A valid hash of a random password, used to spend comparable time when a login names a
/// user that doesn't exist.
pub(crate) const DUMMY_HASH: &str =
    "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$4bQ6q0u3tyhqF0GQ0YyVf0oZ9dJxkCw4n8l6PXp1rRk";

pub async fn hash_password(password: &str) -> StoreResult<String> {
    let password = password.to_owned();
    tokio::task::spawn_blocking(move || {
        // Random 16-byte salt from the OS RNG.
        PasswordHasher::<PasswordHash>::hash_password(&Argon2::default(), password.as_bytes())
            .map(|h| h.to_string())
            .map_err(|_| StoreError::Hash)
    })
    .await
    .map_err(|_| StoreError::Hash)?
}

pub async fn verify_password(password: &str, hash: &str) -> StoreResult<bool> {
    let password = password.to_owned();
    let hash = hash.to_owned();
    tokio::task::spawn_blocking(move || {
        let parsed = PasswordHash::new(&hash).map_err(|_| StoreError::Hash)?;
        Ok(Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok())
    })
    .await
    .map_err(|_| StoreError::Hash)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hash_and_verify() {
        let h = hash_password("correct horse").await.unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(!h.contains("correct horse"));
        assert!(verify_password("correct horse", &h).await.unwrap());
        assert!(!verify_password("wrong", &h).await.unwrap());
    }

    #[tokio::test]
    async fn dummy_hash_parses() {
        assert!(!verify_password("anything", DUMMY_HASH).await.unwrap());
    }
}
