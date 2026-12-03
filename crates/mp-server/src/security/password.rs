//! Password verification shared by native accounts and consoles.

use std::sync::LazyLock;

use argon2::{password_hash::SaltString, Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use rand::rngs::OsRng;

use crate::errors::ErrorCode;

/// Creates an Argon2id credential verifier using an independent random salt.
pub(crate) fn hash_argon2id(password: &str) -> Result<String, ErrorCode> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| ErrorCode::General)
}

/// Performs an Argon2id check, including when the account or its Argon2id hash is absent.
pub(crate) fn verify_argon2id(password: &str, saved: Option<&str>) -> bool {
    static DUMMY: LazyLock<String> = LazyLock::new(|| {
        let salt = SaltString::encode_b64(b"native-login-dummy").expect("valid fixed salt");
        Argon2::default()
            .hash_password(b"public fallback verifier", &salt)
            .expect("valid Argon2id fallback verifier parameters")
            .to_string()
    });
    let parsed = saved
        .and_then(|value| PasswordHash::new(value).ok())
        .filter(|hash| hash.algorithm.as_str() == "argon2id");
    let real = parsed.is_some();
    let hash = parsed.unwrap_or_else(|| PasswordHash::new(&DUMMY).expect("generated verifier"));
    let verified = Argon2::default()
        .verify_password(password.as_bytes(), &hash)
        .is_ok();
    real && verified
}
