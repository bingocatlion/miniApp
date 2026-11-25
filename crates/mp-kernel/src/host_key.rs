//! Host credential generation and signing-key derivation shared with host SDKs.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use data_encoding::BASE32_NOPAD;
use ring::{
    hkdf,
    rand::{SecureRandom, SystemRandom},
};
use zeroize::Zeroizing;

const SIGN_KEY_INFO: &[u8] = b"mp-host-sign-v1";

/// The random source could not generate a host credential.
#[derive(Debug, thiserror::Error)]
#[error("host key generation failed")]
pub struct HostKeyGenerationError;

/// Fresh host credential material. The secret is cleared when the owner is dropped.
pub struct GeneratedHostKey {
    pub host_key: String,
    pub secret: Zeroizing<String>,
}

impl GeneratedHostKey {
    /// Generate an RFC 4648 base32 key ID and an independent unpadded base64url secret.
    pub fn generate() -> Result<Self, HostKeyGenerationError> {
        let random = SystemRandom::new();
        let mut id_bytes = [0; 15];
        let mut secret_bytes = Zeroizing::new([0; 32]);
        random
            .fill(&mut id_bytes)
            .map_err(|_| HostKeyGenerationError)?;
        random
            .fill(secret_bytes.as_mut_slice())
            .map_err(|_| HostKeyGenerationError)?;
        let mut secret = Zeroizing::new(String::with_capacity(43));
        URL_SAFE_NO_PAD.encode_string(secret_bytes.as_slice(), &mut secret);
        Ok(Self {
            host_key: format!("hk_{}", BASE32_NOPAD.encode(&id_bytes)),
            secret,
        })
    }
}

/// Derive the 32-byte signing key from the UTF-8 bytes of the delivered credential strings.
pub fn derive_sign_key(host_key: &str, secret: &str) -> Zeroizing<[u8; 32]> {
    let info = [SIGN_KEY_INFO];
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, host_key.as_bytes()).extract(secret.as_bytes());
    let mut key = Zeroizing::new([0; 32]);
    prk.expand(&info, hkdf::HKDF_SHA256)
        .expect("the fixed HKDF-SHA256 length fits")
        .fill(key.as_mut_slice())
        .expect("the destination has exactly 32 bytes");
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The service and hosts derive the same key from the exact wire strings.
    #[test]
    fn should_match_the_host_hkdf_vector() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../docs/contracts/fixtures/host-key-kdf.json"
        ))
        .unwrap();
        let bytes = |field| {
            fixture[field]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| u8::try_from(value.as_u64().unwrap()).unwrap())
                .collect::<Vec<_>>()
        };
        let host_key = format!("hk_{}", BASE32_NOPAD.encode(&bytes("host_key_bytes")));
        let secret = URL_SAFE_NO_PAD.encode(bytes("secret_random_bytes"));
        let result = derive_sign_key(&host_key, &secret);
        assert_eq!(result.as_slice(), bytes("sign_key_bytes"));
        assert!(*result != *derive_sign_key("another-host", &secret));
        assert!(*result != *derive_sign_key(&host_key, "another-secret"));
    }

    /// Generation respects the two independent wire formats.
    #[test]
    fn should_generate_canonical_host_credentials() {
        let first = GeneratedHostKey::generate().unwrap();
        let second = GeneratedHostKey::generate().unwrap();
        assert_eq!(first.host_key.len(), 27);
        assert_eq!(
            BASE32_NOPAD
                .decode(first.host_key.strip_prefix("hk_").unwrap().as_bytes())
                .unwrap()
                .len(),
            15
        );
        assert_eq!(first.secret.len(), 43);
        assert_eq!(
            URL_SAFE_NO_PAD
                .decode(first.secret.as_bytes())
                .unwrap()
                .len(),
            32
        );
        assert_ne!(first.host_key, second.host_key);
        assert!(first.secret != second.secret);
    }
}
