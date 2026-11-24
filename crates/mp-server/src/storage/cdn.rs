//! Single-object CDN signing and verification.

use std::{sync::Arc, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use sha2::Sha256;

use super::{
    object_key::is_portable_object_key, ObjectKey, PresignedUrl, StorageBackend, StorageError,
};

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
    /// The fallback origin could not issue a download URL.
    #[error(transparent)]
    Storage(#[from] StorageError),
}

/// Issues an object download URL for the configured delivery path.
pub struct CdnSigner {
    target: SigningTarget,
}

enum SigningTarget {
    Cdn(Box<CdnEndpoint>),
    Storage {
        backend: Arc<dyn StorageBackend>,
        bucket: String,
    },
}

impl CdnSigner {
    /// Creates an issuer for a configured CDN directory and signing key.
    pub fn new(base: &str, key: &[u8]) -> Result<Self, CdnSignError> {
        Ok(Self {
            target: SigningTarget::Cdn(Box::new(CdnEndpoint::new(base, key)?)),
        })
    }

    /// Delegates to the origin's download signer when no CDN is configured.
    pub fn from_storage(backend: Arc<dyn StorageBackend>, bucket: String) -> Self {
        Self {
            target: SigningTarget::Storage { backend, bucket },
        }
    }

    /// Signs one object using the configured delivery path.
    pub async fn sign(
        &self,
        key: &ObjectKey,
        lifetime: Duration,
    ) -> Result<PresignedUrl, CdnSignError> {
        self.sign_at(key, lifetime, chrono::Utc::now().timestamp())
            .await
    }

    /// Checks a CDN-issued URL against the configured edge and current time.
    pub fn verify(&self, url: &str) -> bool {
        self.verify_at(url, chrono::Utc::now().timestamp())
    }

    /// Signs at a supplied Unix second, passing the exact lifetime to the storage origin.
    async fn sign_at(
        &self,
        key: &ObjectKey,
        lifetime: Duration,
        issued_at: i64,
    ) -> Result<PresignedUrl, CdnSignError> {
        let seconds = lifetime.as_secs();
        if seconds == 0 || lifetime.subsec_nanos() != 0 {
            return Err(CdnSignError::InvalidLifetime);
        }
        match &self.target {
            SigningTarget::Cdn(cdn) => cdn.sign_at(key, seconds, issued_at),
            SigningTarget::Storage { backend, bucket } => {
                let signed = backend
                    .generate_presigned_download_url(bucket, key.as_str(), seconds)
                    .await?;
                tracing::debug!(target: "storage.cdn", expires_at = signed.expires_at, "signed origin object");
                Ok(signed)
            }
        }
    }

    /// Checks only URLs issued by the configured CDN edge.
    fn verify_at(&self, url: &str, now: i64) -> bool {
        match &self.target {
            SigningTarget::Cdn(cdn) => cdn.verify_at(url, now),
            SigningTarget::Storage { .. } => false,
        }
    }
}

struct CdnEndpoint {
    base_directory: String,
    mac: SigningMac,
}

impl CdnEndpoint {
    /// Creates an issuer for a configured CDN directory and signing key.
    fn new(base: &str, key: &[u8]) -> Result<Self, CdnSignError> {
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

    /// Signs one exact storage object at the supplied Unix second.
    fn sign_at(
        &self,
        key: &ObjectKey,
        seconds: u64,
        issued_at: i64,
    ) -> Result<PresignedUrl, CdnSignError> {
        let expires_at = rounded_expiry(issued_at, seconds)?;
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
fn rounded_expiry(issued_at: i64, lifetime: u64) -> Result<i64, CdnSignError> {
    let lifetime_secs = i64::try_from(lifetime).map_err(|_| CdnSignError::InvalidLifetime)?;
    if issued_at < 0 {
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
    #[tokio::test]
    async fn should_sign_one_cdn_url_per_minute_and_expire_at_its_boundary() {
        let base = "https://cdn.example.test/cache";
        let signer = CdnSigner::new(base, &[0x5a; 32]).unwrap();
        let key = ObjectKey::package(Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let ttl = Duration::from_secs(600);
        let signed = signer.sign_at(&key, ttl, 1_000).await.unwrap();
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
                signer.sign_at(&key, ttl, same_minute).await.unwrap().url,
                signed.url
            );
        }
        let next_minute = signer.sign_at(&key, ttl, 1_020).await.unwrap();
        assert_eq!(next_minute.expires_at, 1_680);
        assert_ne!(next_minute.url, signed.url);

        assert!(signer.verify_at(&signed.url, 1_619));
        assert!(!signer.verify_at(&signed.url, 1_620));
        let different_origin =
            CdnSigner::new("https://another.example.test/cache", &[0x5a; 32]).unwrap();
        assert!(!different_origin.verify_at(&signed.url, 1_619));
    }

    /// Verifies the exact MF-17 boundary with the application origin's signature checker.
    #[tokio::test]
    async fn should_expire_the_origin_package_url_after_600_seconds() {
        use crate::config::{FileSystemConfig, StorageModeConfig, StorageTransferConfig};
        use crate::storage::FileStorage;

        let filesystem = FileSystemConfig {
            storage_mode: StorageModeConfig::Local,
            ..Default::default()
        };
        let config = StorageTransferConfig {
            base_url: Some("http://127.0.0.1:40507".into()),
            signing_key: Some(
                format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()).into(),
            ),
        };
        let backend = FileStorage::new(&filesystem, &config).unwrap().backend();
        let signer = CdnSigner::from_storage(backend.clone(), "private".into());
        let key = ObjectKey::package(
            Uuid::from_u128(11),
            Uuid::from_u128(12),
            Uuid::from_u128(13),
        );

        let before = chrono::Utc::now().timestamp();
        let signed = signer.sign(&key, Duration::from_secs(600)).await.unwrap();
        let after = chrono::Utc::now().timestamp();
        assert!((before + 600..=after + 600).contains(&signed.expires_at));
        assert_eq!(signed.method, "GET");

        let url = reqwest::Url::parse(&signed.url).unwrap();
        assert_eq!(url.port(), Some(40507));
        let ticket = url
            .query_pairs()
            .find_map(|(name, value)| (name == "ticket").then_some(value))
            .unwrap();
        let origin = backend.transfer_signer().unwrap();
        let claim = origin
            .verify_at(&ticket, "GET", signed.expires_at - 1)
            .unwrap();
        assert_eq!(claim.bucket, "private");
        assert_eq!(claim.key, key.as_str());
        assert!(origin
            .verify_at(&ticket, "GET", signed.expires_at)
            .is_none());
    }
}
