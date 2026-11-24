//! Single-object CDN signing and verification.

use std::time::Duration;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use sha2::Sha256;

use super::{object_key::is_portable_object_key, ObjectKey, PresignedUrl};

const SECONDS_PER_MINUTE: i64 = 60;
const ENCODED_MAC_LEN: usize = 43;
type SigningMac = Hmac<Sha256>;

/// A failure to configure the signer or issue a URL.
#[derive(Debug, thiserror::Error)]
pub enum CdnSignError {
    /// The configured CDN origin or key is invalid.
    #[error("invalid CDN signer configuration")]
    InvalidConfig,
    /// The requested expiration cannot be represented.
    #[error("invalid CDN signing lifetime")]
    InvalidLifetime,
}

/// Issues URLs accepted by the CDN verification contract.
pub struct CdnSigner {
    base_directory: String,
    mac: SigningMac,
}

impl CdnSigner {
    /// Creates an issuer for a configured CDN directory and signing key.
    pub fn new(base: &str, key: &[u8]) -> Result<Self, CdnSignError> {
        let base = reqwest::Url::parse(base).map_err(|_| CdnSignError::InvalidConfig)?;
        if !matches!(base.scheme(), "http" | "https")
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || key.len() < 32
        {
            return Err(CdnSignError::InvalidConfig);
        }
        Ok(Self {
            base_directory: format!("{}/", base.as_str().trim_end_matches('/')),
            mac: SigningMac::new_from_slice(key).map_err(|_| CdnSignError::InvalidConfig)?,
        })
    }

    /// Signs one exact storage object with a lifetime expressed in whole seconds.
    pub async fn sign(
        &self,
        key: &ObjectKey,
        lifetime: Duration,
    ) -> Result<PresignedUrl, CdnSignError> {
        self.sign_at(key, lifetime, chrono::Utc::now().timestamp())
    }

    /// Checks a signed object URL against the configured CDN and current time.
    pub fn verify(&self, url: &str) -> bool {
        self.verify_at(url, chrono::Utc::now().timestamp())
    }

    /// Signs one exact storage object at the supplied Unix second.
    fn sign_at(
        &self,
        key: &ObjectKey,
        lifetime: Duration,
        issued_at: i64,
    ) -> Result<PresignedUrl, CdnSignError> {
        let expires_at = rounded_expiry(issued_at, lifetime)?;
        let key = key.as_str();
        let tag = URL_SAFE_NO_PAD.encode(self.object_mac(key, expires_at).finalize().into_bytes());
        tracing::debug!(target: "storage.cdn", expires_at, "signed CDN object");
        Ok(PresignedUrl {
            url: format!("{}{key}?exp={expires_at}&sig={tag}", self.base_directory),
            expires_at,
            method: "GET".into(),
        })
    }

    /// Verifies the canonical URL as emitted by this issuer.
    fn verify_at(&self, url: &str, now: i64) -> bool {
        let Some(relative) = url.strip_prefix(&self.base_directory) else {
            return false;
        };
        let Some((key, query)) = relative.split_once("?exp=") else {
            return false;
        };
        let Some((expiry_text, signature)) = query.split_once("&sig=") else {
            return false;
        };
        let Ok(expiry) = expiry_text.parse::<i64>() else {
            return false;
        };
        if expiry <= now
            || expiry % SECONDS_PER_MINUTE != 0
            || expiry_text != expiry.to_string()
            || !is_portable_object_key(key)
            || signature.len() != ENCODED_MAC_LEN
        {
            return false;
        }
        let Ok(tag) = URL_SAFE_NO_PAD.decode(signature) else {
            return false;
        };
        self.object_mac(key, expiry).verify_slice(&tag).is_ok()
    }

    /// Builds the canonical HMAC over the exact path and timestamp.
    fn object_mac(&self, key: &str, expiry: i64) -> SigningMac {
        let mut mac = self.mac.clone();
        mac.update(b"/");
        mac.update(key.as_bytes());
        mac.update(b"\n");
        mac.update(expiry.to_string().as_bytes());
        mac
    }
}

/// Uses the final second of the signing minute so every URL in it grants the requested lifetime.
fn rounded_expiry(issued_at: i64, lifetime: Duration) -> Result<i64, CdnSignError> {
    let lifetime_secs =
        i64::try_from(lifetime.as_secs()).map_err(|_| CdnSignError::InvalidLifetime)?;
    if issued_at < 0 || lifetime_secs == 0 || lifetime.subsec_nanos() != 0 {
        return Err(CdnSignError::InvalidLifetime);
    }

    let minute_start = issued_at - issued_at % SECONDS_PER_MINUTE;
    let deadline = minute_start
        .checked_add(SECONDS_PER_MINUTE - 1)
        .and_then(|last_second| last_second.checked_add(lifetime_secs))
        .ok_or(CdnSignError::InvalidLifetime)?;
    let to_boundary = (SECONDS_PER_MINUTE - deadline % SECONDS_PER_MINUTE) % SECONDS_PER_MINUTE;
    deadline
        .checked_add(to_boundary)
        .ok_or(CdnSignError::InvalidLifetime)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    /// Verifies the canonical MAC, minute boundaries and expiry at the edge.
    #[test]
    fn should_sign_one_cdn_url_per_minute_and_expire_at_its_boundary() {
        let base = "https://cdn.example.test/cache";
        let signer = CdnSigner::new(base, &[0x5a; 32]).unwrap();
        let key = ObjectKey::package(Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let ttl = Duration::from_secs(600);
        let signed = signer.sign_at(&key, ttl, 1_000).unwrap();
        assert_eq!(signed.method, "GET");
        assert_eq!(signed.expires_at, 1_620);
        assert_eq!(
            signed.url,
            format!(
                "{base}/{}?exp=1620&sig=tCYhZ9Rd6zEGfpq77h5nrhiSxXWKpH1vmb3fjjVzCag",
                key.as_str()
            )
        );

        for same_minute in [960, 1_019] {
            assert_eq!(
                signer.sign_at(&key, ttl, same_minute).unwrap().url,
                signed.url
            );
        }
        let next_minute = signer.sign_at(&key, ttl, 1_020).unwrap();
        assert_eq!(next_minute.expires_at, 1_680);
        assert_ne!(next_minute.url, signed.url);

        assert!(signer.verify_at(&signed.url, 1_619));
        assert!(!signer.verify_at(&signed.url, 1_620));
        let different_origin =
            CdnSigner::new("https://another.example.test/cache", &[0x5a; 32]).unwrap();
        assert!(!different_origin.verify_at(&signed.url, 1_619));
    }
}
