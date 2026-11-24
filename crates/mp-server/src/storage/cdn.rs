//! Single-object CDN signing and verification.

use std::{sync::Arc, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use percent_encoding::percent_decode_str;
use sha2::Sha256;

use super::{
    object_key::{is_portable_object_key, MAX_OBJECT_KEY_BYTES},
    ObjectKey, PresignedUrl, StorageBackend, StorageError,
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
    /// The web prefix is not a portable directory key.
    #[error("invalid CDN directory prefix")]
    InvalidPrefix,
    /// Origin storage only provides signatures for individual objects.
    #[error("CDN prefix signing is unavailable without a CDN")]
    PrefixUnsupported,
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

    /// Signs a directory by its complete storage prefix, including the trailing slash.
    pub fn sign_prefix(
        &self,
        prefix: &str,
        lifetime: Duration,
    ) -> Result<PresignedUrl, CdnSignError> {
        self.sign_prefix_at(prefix, lifetime, chrono::Utc::now().timestamp())
    }

    /// Verifies a signed directory URL after a relative asset path is appended.
    pub fn verify_prefix(&self, url: &str) -> bool {
        self.verify_prefix_at(url, chrono::Utc::now().timestamp())
    }

    /// Signs the granted prefix at the supplied Unix second.
    fn sign_prefix_at(
        &self,
        prefix: &str,
        lifetime: Duration,
        issued_at: i64,
    ) -> Result<PresignedUrl, CdnSignError> {
        match &self.target {
            SigningTarget::Cdn(cdn) => {
                cdn.sign_prefix_at(prefix, whole_seconds(lifetime)?, issued_at)
            }
            SigningTarget::Storage { .. } => Err(CdnSignError::PrefixUnsupported),
        }
    }

    /// Verifies that the concrete asset path descends from the signed directory.
    fn verify_prefix_at(&self, url: &str, now: i64) -> bool {
        match &self.target {
            SigningTarget::Cdn(cdn) => cdn.verify_prefix_at(url, now),
            SigningTarget::Storage { .. } => false,
        }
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
        let seconds = whole_seconds(lifetime)?;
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
        let tag = self.encoded_tag(key, expires_at);
        tracing::debug!(target: "storage.cdn", expires_at, "signed CDN object");
        Ok(PresignedUrl {
            url: format!("{}{key}?exp={expires_at}&sig={tag}", self.base_directory),
            expires_at,
            method: "GET".into(),
        })
    }

    /// Signs a portable directory prefix for browser paths resolved relative to the returned URL.
    fn sign_prefix_at(
        &self,
        prefix: &str,
        seconds: u64,
        issued_at: i64,
    ) -> Result<PresignedUrl, CdnSignError> {
        if !prefix.strip_suffix('/').is_some_and(is_portable_object_key)
            || prefix.len() > MAX_OBJECT_KEY_BYTES
        {
            return Err(CdnSignError::InvalidPrefix);
        }
        let expires_at = rounded_expiry(issued_at, seconds)?;
        let tag = self.encoded_tag(prefix, expires_at);
        tracing::debug!(target: "storage.cdn", expires_at, "signed CDN directory");
        Ok(PresignedUrl {
            url: format!("{}_s/{expires_at}/{tag}/{prefix}", self.base_directory),
            expires_at,
            method: "GET".into(),
        })
    }

    /// Verifies the canonical object URL as emitted by this issuer.
    fn verify_at(&self, url: &str, now: i64) -> bool {
        let Some(relative) = url.strip_prefix(&self.base_directory) else {
            return false;
        };
        let Some((key, query)) = relative.split_once("?exp=") else {
            return false;
        };
        let Some((expiry, signature)) = query.split_once("&sig=") else {
            return false;
        };
        let Some(tag) = decode_tag(signature) else {
            return false;
        };
        valid_expiry(expiry, now)
            && is_portable_object_key(key)
            && self.path_mac(key, expiry).verify_slice(&tag).is_ok()
    }

    /// Verifies one directory grant against the concrete asset path.
    fn verify_prefix_at(&self, url: &str, now: i64) -> bool {
        let Some(relative) = url
            .strip_prefix(&self.base_directory)
            .and_then(|relative| relative.strip_prefix("_s/"))
        else {
            return false;
        };
        let mut components = relative.splitn(3, '/');
        let (Some(expiry), Some(signature), Some(asset)) =
            (components.next(), components.next(), components.next())
        else {
            return false;
        };
        let Some(tag) = decode_tag(signature) else {
            return false;
        };
        let path = asset.split_once('?').map_or(asset, |(path, _)| path);
        valid_expiry(expiry, now)
            && valid_asset_path(path)
            && self.matches_directory(path, expiry, &tag)
    }

    /// Authenticates directory boundaries while hashing the path a single time.
    fn matches_directory(&self, path: &str, expiry: &str, tag: &[u8]) -> bool {
        let mut mac = self.mac.clone();
        mac.update(b"/");
        let mut start = 0;
        for (slash, _) in path.match_indices('/') {
            let end = slash + 1;
            mac.update(&path.as_bytes()[start..end]);
            if with_expiry(mac.clone(), expiry).verify_slice(tag).is_ok() {
                return true;
            }
            start = end;
        }
        false
    }

    /// Encodes a canonical object or complete directory signature.
    fn encoded_tag(&self, path: &str, expires_at: i64) -> String {
        URL_SAFE_NO_PAD.encode(
            self.path_mac(path, &expires_at.to_string())
                .finalize()
                .into_bytes(),
        )
    }

    /// Builds the canonical HMAC over the exact path and timestamp.
    fn path_mac(&self, path: &str, expiry: &str) -> SigningMac {
        let mut mac = self.mac.clone();
        mac.update(b"/");
        mac.update(path.as_bytes());
        with_expiry(mac, expiry)
    }
}

/// Checks the size and decoded segments before authorizing a browser asset path.
fn valid_asset_path(path: &str) -> bool {
    if path.len() > MAX_OBJECT_KEY_BYTES * 3 {
        return false;
    }
    let relative = path.strip_suffix('/').unwrap_or(path);
    let decoded_with_separators = relative.split('/').try_fold(0, |bytes, segment| {
        decoded_asset_segment_size(segment).map(|length| bytes + length + 1)
    });
    let implicit_separator = usize::from(!path.ends_with('/'));
    decoded_with_separators.is_some_and(|bytes| bytes <= MAX_OBJECT_KEY_BYTES + implicit_separator)
}

/// Resolves one URI segment without accepting controls or a decoded path separator.
fn decoded_asset_segment_size(segment: &str) -> Option<usize> {
    let raw = segment.as_bytes();
    if raw
        .iter()
        .any(|byte| matches!(byte, b' ' | b'#') || byte.is_ascii_control())
        || segment.match_indices('%').any(|(index, _)| {
            !raw.get(index + 1..index + 3)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        })
    {
        return None;
    }
    let decoded = percent_decode_str(segment).decode_utf8().ok()?;
    if matches!(decoded.as_ref(), "" | "." | "..")
        || decoded
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '/' | '\\'))
    {
        return None;
    }
    Some(decoded.len())
}

/// Appends the timestamp separator and canonical expiration to a MAC with a path.
fn with_expiry(mut mac: SigningMac, expiry: &str) -> SigningMac {
    mac.update(b"\n");
    mac.update(expiry.as_bytes());
    mac
}

/// Decodes a URL-safe signature of the expected fixed length.
fn decode_tag(signature: &str) -> Option<Vec<u8>> {
    if signature.len() != ENCODED_MAC_LEN {
        return None;
    }
    URL_SAFE_NO_PAD.decode(signature).ok()
}

/// Accepts canonical future Unix seconds on a minute boundary.
fn valid_expiry(text: &str, now: i64) -> bool {
    text.parse::<i64>().is_ok_and(|expiry| {
        expiry > now && expiry % SECONDS_PER_MINUTE == 0 && text == expiry.to_string()
    })
}

/// Validates the integer seconds shared by origin and CDN links.
fn whole_seconds(lifetime: Duration) -> Result<u64, CdnSignError> {
    if lifetime.is_zero() || lifetime.subsec_nanos() != 0 {
        return Err(CdnSignError::InvalidLifetime);
    }
    Ok(lifetime.as_secs())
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

    /// Verifies a browser URL can address assets under exactly the signed web directory.
    #[test]
    fn should_limit_cdn_prefix_urls_to_assets_under_the_signed_directory() {
        use crate::config::{FileSystemConfig, StorageModeConfig};
        use crate::storage::create_storage_backend;

        let base = "https://cdn.example.test/cache";
        let signer = CdnSigner::new(base, &[0x5a; 32]).unwrap();
        let key = ObjectKey::package(Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let prefix = format!("{}/web/", key.as_str().strip_suffix(".zip").unwrap());
        let ttl = Duration::from_secs(24 * 60 * 60);
        let signed = signer.sign_prefix_at(&prefix, ttl, 1_000).unwrap();
        assert_eq!(signed.expires_at, 87_420);
        assert_eq!(signed.method, "GET");
        assert_eq!(
            signed.url,
            format!("{base}/_s/87420/aSBiqqZdOt4M6qDAqcCf7DY3yfVHrxpsI7WUwy73vjQ/{prefix}")
        );

        let resource = format!("{}pages/index.js", signed.url);
        assert!(signer.verify_prefix_at(&resource, signed.expires_at - 1));
        assert!(signer.verify_prefix_at(&format!("{resource}?v=42"), signed.expires_at - 1));
        assert!(!signer.verify_prefix_at(&resource, signed.expires_at));
        let neighboring_directory = resource.replace("/web/", "/web-preview/");
        assert!(!signer.verify_prefix_at(&neighboring_directory, signed.expires_at - 1));
        assert!(matches!(
            signer.sign_prefix_at(prefix.trim_end_matches('/'), ttl, 1_000),
            Err(CdnSignError::InvalidPrefix)
        ));

        let filesystem = FileSystemConfig {
            storage_mode: StorageModeConfig::Local,
            ..Default::default()
        };
        let origin = CdnSigner::from_storage(create_storage_backend(&filesystem), "private".into());
        assert!(matches!(
            origin.sign_prefix(&prefix, ttl),
            Err(CdnSignError::PrefixUnsupported)
        ));
    }

    /// Web packages preserve UTF-8 filenames and browsers encode them in resource URLs.
    #[test]
    fn should_accept_browser_encoded_web_assets_under_signed_prefix() {
        let signer = CdnSigner::new("https://cdn.example.test", &[0x5a; 32]).unwrap();
        let signed = signer
            .sign_prefix_at("assets/web/", Duration::from_secs(600), 1_000)
            .unwrap();
        let browser = reqwest::Url::parse(&signed.url)
            .unwrap()
            .join("images/图 标@2x.png")
            .unwrap();
        assert!(
            signer.verify_prefix_at(browser.as_str(), signed.expires_at - 1),
            "a browser-encoded UTF-8 asset belongs to the signed directory"
        );
        let ordinary = format!("{}images/icon@2x.png", signed.url);
        assert!(signer.verify_prefix_at(&ordinary, signed.expires_at - 1));
        let malformed = format!("{}images/icon%XZ.png", signed.url);
        assert!(!signer.verify_prefix_at(&malformed, signed.expires_at - 1));
    }

    /// Runs the shared contract with vectors computed independently from the Rust signer.
    #[tokio::test]
    async fn should_match_all_shared_cdn_edge_vectors() {
        use serde::Deserialize;

        #[derive(Deserialize)]
        struct Fixture {
            schema_version: u8,
            base_url: String,
            test_key_hex: String,
            cases: Vec<Vector>,
        }

        #[derive(Clone, Copy, Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Mode {
            Object { package_ids: [Uuid; 3] },
            Prefix,
        }

        #[derive(Deserialize)]
        struct Vector {
            name: String,
            #[serde(flatten)]
            mode: Mode,
            signed_path: String,
            issued_at: i64,
            lifetime_seconds: u64,
            expires_at: i64,
            signed_url: String,
            verification: Vec<Verification>,
        }

        #[derive(Deserialize)]
        struct Verification {
            url: String,
            now: i64,
            accepted: bool,
        }

        let fixture: Fixture = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/contracts/fixtures/cdn-sign-vectors.json"
        )))
        .unwrap();
        assert_eq!(fixture.schema_version, 1);
        let object_count = fixture
            .cases
            .iter()
            .filter(|vector| matches!(vector.mode, Mode::Object { .. }))
            .count();
        assert!(object_count >= 10, "object vector coverage");
        assert!(
            fixture.cases.len() - object_count >= 10,
            "prefix vector coverage"
        );

        let secret = hex::decode(&fixture.test_key_hex).unwrap();
        let signer = CdnSigner::new(&fixture.base_url, &secret).unwrap();
        for vector in fixture.cases {
            let lifetime = Duration::from_secs(vector.lifetime_seconds);
            let signed = match vector.mode {
                Mode::Object {
                    package_ids: [tenant, app, version],
                } => {
                    let object = ObjectKey::package(tenant, app, version);
                    assert_eq!(object.as_str(), vector.signed_path, "{}", vector.name);
                    signer
                        .sign_at(&object, lifetime, vector.issued_at)
                        .await
                        .unwrap()
                }
                Mode::Prefix => signer
                    .sign_prefix_at(&vector.signed_path, lifetime, vector.issued_at)
                    .unwrap(),
            };
            assert_eq!(signed.url, vector.signed_url, "{}", vector.name);
            assert_eq!(signed.expires_at, vector.expires_at, "{}", vector.name);
            for (i, step) in vector.verification.into_iter().enumerate() {
                let accepted = match vector.mode {
                    Mode::Object { .. } => signer.verify_at(&step.url, step.now),
                    Mode::Prefix => signer.verify_prefix_at(&step.url, step.now),
                };
                assert_eq!(
                    accepted,
                    step.accepted,
                    "{} validation {}",
                    vector.name,
                    i + 1
                );
            }
        }
    }
}
