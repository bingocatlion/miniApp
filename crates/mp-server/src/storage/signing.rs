//! Signs application-served transfers over a configured storage backend.

use std::path::Component;

use chrono::Utc;
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

use super::{
    object_key::{is_portable_object_key, valid_segment},
    PresignedUrl, StorageError, MAX_MULTIPART_PARTS, PLATFORM_EXPORTS_BUCKET,
};
use crate::config::{FileSystemConfig, StorageModeConfig, StorageTransferConfig};

/// The data-plane endpoint for a signed storage transfer.
pub(crate) const TRANSFER_PATH: &str = "/api/v1/storage/transfer";
const MAX_TTL_SECONDS: u64 = 7 * 24 * 60 * 60;
const MAX_TICKET_BYTES: usize = 8_192;

/// The exact operation granted by a transfer URL.
#[derive(Deserialize, Serialize)]
pub(super) enum TransferOperation {
    Download,
    Upload,
    Part { upload_id: String, number: i32 },
}

impl TransferOperation {
    /// Returns the HTTP method authorized for this operation.
    pub(super) fn method(&self) -> &'static str {
        match self {
            Self::Download => "GET",
            Self::Upload | Self::Part { .. } => "PUT",
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(super) struct TransferClaims {
    aud: String,
    exp: i64,
    pub(super) bucket: String,
    pub(super) key: String,
    pub(super) operation: TransferOperation,
}

/// Issues and verifies storage-only capabilities for one public application origin.
pub struct TransferSigner {
    endpoint: reqwest::Url,
    audience: String,
    encoding_key: EncodingKey,
    decoding_key: DecodingKey,
    validation: Validation,
    allowed_buckets: Vec<String>,
    local: bool,
}

impl TransferSigner {
    /// Constructs a signer for configured local and proxy storage.
    pub(super) fn configured(
        config: &StorageTransferConfig,
        filesystem: &FileSystemConfig,
    ) -> Result<Option<Self>, StorageError> {
        if matches!(filesystem.storage_mode, StorageModeConfig::DirectS3) {
            return Ok(None);
        }
        let (base_url, signing_key) = match (&config.base_url, &config.signing_key) {
            (None, None) => return Ok(None),
            (Some(url), Some(key)) => (url, key.expose().as_bytes()),
            _ => {
                return Err(StorageError::ConfigError(
                    "storage_transfer.base_url and storage_transfer.signing_key are required together".into(),
                ));
            }
        };
        let endpoint = reqwest::Url::parse(base_url)
            .ok()
            .filter(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.host().is_some()
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.username().is_empty()
                    && url.password().is_none()
            })
            .ok_or_else(|| {
                StorageError::ConfigError("storage_transfer.base_url must be an HTTP origin".into())
            })?;
        if signing_key.len() < 32 {
            return Err(StorageError::ConfigError(
                "storage_transfer.signing_key must be at least 32 bytes".into(),
            ));
        }
        let endpoint = endpoint
            .join(TRANSFER_PATH)
            .map_err(|_| StorageError::ConfigError("invalid storage transfer endpoint".into()))?;
        let audience = format!("mp-storage-transfer:{}", endpoint);
        let mut validation = Validation::new(Algorithm::HS256);
        // The transfer verifier applies the exact expiry to its request clock.
        validation.validate_exp = false;
        validation.set_required_spec_claims(&["exp", "aud"]);
        validation.set_audience(&[&audience]);
        let local = matches!(filesystem.storage_mode, StorageModeConfig::Local);
        let buckets = if local {
            &filesystem.local.buckets
        } else {
            &filesystem.s3.buckets
        };
        Ok(Some(Self {
            endpoint,
            audience,
            encoding_key: EncodingKey::from_secret(signing_key),
            decoding_key: DecodingKey::from_secret(signing_key),
            validation,
            allowed_buckets: buckets.iter().map(|bucket| bucket.name.clone()).collect(),
            local,
        }))
    }

    /// Binds an operation, object and expiration to an authenticated URL.
    pub(super) fn sign(
        &self,
        bucket: &str,
        key: &str,
        operation: TransferOperation,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        self.validate_target(bucket, key, &operation)?;
        if !(1..=MAX_TTL_SECONDS).contains(&expires_in) {
            return Err(StorageError::PresignedUrlError(
                "transfer lifetime must be between one second and seven days".into(),
            ));
        }
        let method = operation.method().to_owned();
        let expires_at = Utc::now().timestamp() + expires_in as i64;
        let claims = TransferClaims {
            aud: self.audience.clone(),
            exp: expires_at,
            bucket: bucket.into(),
            key: key.into(),
            operation,
        };
        let ticket = encode(&Header::new(Algorithm::HS256), &claims, &self.encoding_key)
            .map_err(|_| StorageError::PresignedUrlError("failed to sign transfer".into()))?;
        let mut url = self.endpoint.clone();
        url.query_pairs_mut().append_pair("ticket", &ticket);
        Ok(PresignedUrl {
            url: url.into(),
            expires_at,
            method,
        })
    }

    /// Verifies authentication, expiration, method and the configured object scope before storage access.
    pub(super) fn verify(&self, ticket: &str, method: &str) -> Option<TransferClaims> {
        self.verify_at(ticket, method, Utc::now().timestamp())
    }

    /// Verifies a transfer at the supplied Unix second.
    pub(super) fn verify_at(&self, ticket: &str, method: &str, now: i64) -> Option<TransferClaims> {
        if ticket.len() > MAX_TICKET_BYTES {
            return None;
        }
        let claims = decode::<TransferClaims>(ticket, &self.decoding_key, &self.validation)
            .ok()?
            .claims;
        if claims.exp <= now || claims.operation.method() != method {
            return None;
        }
        self.validate_target(&claims.bucket, &claims.key, &claims.operation)
            .ok()?;
        Some(claims)
    }

    /// Restricts the public transfer surface to configured file buckets and safe object identities.
    fn validate_target(
        &self,
        bucket: &str,
        key: &str,
        operation: &TransferOperation,
    ) -> Result<(), StorageError> {
        if bucket == PLATFORM_EXPORTS_BUCKET
            || !super::utils::validate_bucket_name(bucket)
            || !self.allowed_buckets.iter().any(|allowed| allowed == bucket)
        {
            return Err(StorageError::BucketNotFound(bucket.into()));
        }
        if !is_portable_object_key(key)
            || (self.local
                && !super::utils::generate_hash_path(key)
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))))
        {
            return Err(StorageError::PresignedUrlError(
                "invalid transfer object key".into(),
            ));
        }
        if let TransferOperation::Part { upload_id, number } = operation {
            if !(1..=MAX_MULTIPART_PARTS).contains(number)
                || upload_id.is_empty()
                || upload_id.len() > 1_024
                || (self.local && !valid_segment(upload_id))
            {
                return Err(StorageError::PresignedUrlError(
                    "invalid transfer part".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Resolves a signer for backends serving transfers through mp-server.
pub(super) fn required_signer(
    signer: Option<&TransferSigner>,
) -> Result<&TransferSigner, StorageError> {
    signer.ok_or_else(|| {
        StorageError::PresignedUrlError(
            "Presigned URLs are not supported by this storage backend".into(),
        )
    })
}
