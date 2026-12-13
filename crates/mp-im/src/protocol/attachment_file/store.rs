//! Signed, bounded S3 access for the standalone IM object namespace.

mod multipart;

use std::{
    collections::HashMap,
    io::Read,
    time::{Duration, SystemTime},
};

use aws_credential_types::Credentials;
use aws_sigv4::{
    http_request::{
        sign, PayloadChecksumKind, PercentEncodingMode, SignableBody, SignableRequest,
        SignatureLocation, SigningSettings, UriPathNormalizationMode,
    },
    sign::v4,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use im_protocol::ProtocolResult;
use reqwest::{
    blocking::{Client, Response},
    header::{HeaderName, HeaderValue, CONTENT_RANGE, ETAG},
    redirect::Policy,
    Method, StatusCode, Url,
};
use uuid::Uuid;

use crate::protocol::{auth_scope::AuthSessionScope, file_transfer::DownloadedRange};

use super::{error, storage_unavailable, AttachmentS3Config};

const OBJECT_PREFIX: &str = "im-attachments";
const STAGING_PREFIX: &str = "im-attachment-staging";

pub(super) struct S3Store {
    client: Client,
    endpoint: Url,
    bucket: String,
    region: String,
    credentials: Credentials,
}

#[derive(Clone, Copy)]
pub(super) struct ObjectKey {
    pub(super) tenant_id: Uuid,
    pub(super) app_id: i64,
    pub(super) id: Uuid,
}

impl ObjectKey {
    /// Builds the object key from a verified request scope and catalog object ID.
    pub(super) fn for_actor(scope: &AuthSessionScope, id: Uuid) -> Self {
        Self {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            id,
        }
    }
}

impl S3Store {
    /// Accepts an HTTPS bucket endpoint or the isolated HTTP loopback test endpoint.
    pub(super) fn new(config: AttachmentS3Config) -> Result<Self, String> {
        let endpoint =
            Url::parse(&config.endpoint).map_err(|_| "invalid attachment S3 endpoint")?;
        let loopback = matches!(
            endpoint.host_str(),
            Some("127.0.0.1" | "localhost" | "[::1]")
        );
        if endpoint.host_str().is_none()
            || !(endpoint.scheme() == "https" || endpoint.scheme() == "http" && loopback)
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || endpoint.path() != "/"
        {
            return Err(
                "attachment S3 endpoint must have no credentials, path, query or fragment".into(),
            );
        }
        let dns_character = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        let bucket = config.bucket.as_bytes();
        if !(3..=63).contains(&bucket.len())
            || !bucket
                .iter()
                .copied()
                .all(|byte| dns_character(byte) || byte == b'-')
            || !bucket.first().copied().is_some_and(dns_character)
            || !bucket.last().copied().is_some_and(dns_character)
            || config.region.is_empty()
            || !config
                .region
                .bytes()
                .all(|byte| dns_character(byte) || byte == b'-')
            || config.access_key.is_empty()
            || config.secret_key.is_empty()
        {
            return Err("invalid attachment S3 bucket or credentials settings".into());
        }
        let client = Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| "attachment S3 HTTP client unavailable")?;
        Ok(Self {
            client,
            endpoint,
            bucket: config.bucket,
            region: config.region,
            credentials: Credentials::new(
                config.access_key,
                config.secret_key,
                None,
                None,
                "im-attachments",
            ),
        })
    }

    /// Writes once so a later retry cannot replace any already accepted bytes.
    pub(super) fn put_if_absent(&self, key: ObjectKey, bytes: &[u8]) -> ProtocolResult<()> {
        let response = self.request(Method::PUT, key, bytes, &[("if-none-match", "*")])?;
        if response.status().is_success() || response.status() == StatusCode::PRECONDITION_FAILED {
            Ok(())
        } else {
            Err(storage_unavailable())
        }
    }

    /// Reads an exact object size or an exact inclusive range returned by storage.
    pub(super) fn read(
        &self,
        key: ObjectKey,
        size: u64,
        range: Option<&DownloadedRange>,
    ) -> ProtocolResult<Vec<u8>> {
        self.read_at(OBJECT_PREFIX, key, size, range, None)
    }

    /// Reads the staging object before its bytes can be promoted to the message object namespace.
    pub(super) fn read_staging(
        &self,
        key: ObjectKey,
        size: u64,
        etag: Option<&str>,
    ) -> ProtocolResult<Vec<u8>> {
        self.read_at(STAGING_PREFIX, key, size, None, etag)
    }

    /// Validates the object length and range at the selected server-owned namespace.
    fn read_at(
        &self,
        prefix: &str,
        key: ObjectKey,
        size: u64,
        range: Option<&DownloadedRange>,
        etag: Option<&str>,
    ) -> ProtocolResult<Vec<u8>> {
        let range_header = range.map(|range| format!("bytes={}-{}", range.start, range.end));
        let headers = range_header.as_deref().map(|value| [("range", value)]);
        let response = self.request_at(
            Method::GET,
            prefix,
            key,
            &[],
            headers.as_ref().map_or(&[][..], |value| value.as_slice()),
        )?;
        if prefix == STAGING_PREFIX && response.status() == StatusCode::NOT_FOUND {
            return Err(error(409, "ATTACHMENT_UPLOAD_INCOMPLETE"));
        }
        if let Some(etag) = etag {
            if response
                .headers()
                .get(ETAG)
                .and_then(|value| value.to_str().ok())
                .map(|value| value.trim_matches('"'))
                != Some(etag.trim_matches('"'))
            {
                return Err(error(409, "ATTACHMENT_ETAG_MISMATCH"));
            }
        }
        let expected_size = if let Some(range) = range {
            let expected_header =
                format!("bytes {}-{}/{}", range.start, range.end, range.total_size);
            if response.status() != StatusCode::PARTIAL_CONTENT
                || response
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok())
                    != Some(expected_header.as_str())
            {
                return Err(storage_unavailable());
            }
            range.end - range.start + 1
        } else {
            if response.status() != StatusCode::OK {
                return Err(storage_unavailable());
            }
            size
        };
        let mut bytes = Vec::with_capacity(expected_size as usize);
        response
            .take(expected_size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| storage_unavailable())?;
        if bytes.len() as u64 != expected_size {
            return Err(storage_unavailable());
        }
        Ok(bytes)
    }

    /// Deletes a scoped key. S3 also succeeds for an already missing object in an existing bucket.
    pub(super) fn delete(&self, key: ObjectKey) -> ProtocolResult<()> {
        self.delete_at(OBJECT_PREFIX, key)
    }

    /// Deletes only the untrusted staging key from a browser's direct upload.
    pub(super) fn delete_staging(&self, key: ObjectKey) -> ProtocolResult<()> {
        self.delete_at(STAGING_PREFIX, key)
    }

    /// Requires the object store's idempotent successful DELETE status.
    fn delete_at(&self, prefix: &str, key: ObjectKey) -> ProtocolResult<()> {
        let response = self.request_at(Method::DELETE, prefix, key, &[], &[])?;
        if response.status() == StatusCode::NO_CONTENT {
            Ok(())
        } else {
            Err(storage_unavailable())
        }
    }

    /// Signs one immutable, size- and digest-constrained upload to the staging namespace.
    pub(super) fn presign_staging_put(
        &self,
        key: ObjectKey,
        size: i64,
        digest: &[u8; 32],
        md5: Option<&str>,
        signed_at: SystemTime,
        ttl: Duration,
    ) -> ProtocolResult<(Url, HashMap<String, String>)> {
        let url = self.object_url(STAGING_PREFIX, key)?;
        let mut headers = HashMap::from([
            ("content-length".to_owned(), size.to_string()),
            (
                "content-type".to_owned(),
                "application/octet-stream".to_owned(),
            ),
            ("if-none-match".to_owned(), "*".to_owned()),
            ("x-amz-checksum-sha256".to_owned(), STANDARD.encode(digest)),
        ]);
        if let Some(md5) = md5 {
            let raw = hex::decode(md5).map_err(|_| storage_unavailable())?;
            headers.insert("content-md5".to_owned(), STANDARD.encode(raw));
        }
        let url = self.presign_put(url, &headers, signed_at, ttl)?;
        Ok((url, headers))
    }

    /// Signs only the scoped storage URL and the required request headers.
    fn presign_put(
        &self,
        mut url: Url,
        headers: &HashMap<String, String>,
        signed_at: SystemTime,
        ttl: Duration,
    ) -> ProtocolResult<Url> {
        let mut settings = s3_signing_settings();
        settings.signature_location = SignatureLocation::QueryParams;
        settings.expires_in = Some(ttl);
        let identity = self.credentials.clone().into();
        let parameters = v4::SigningParams::builder()
            .identity(&identity)
            .region(&self.region)
            .name("s3")
            .time(signed_at)
            .settings(settings)
            .build()
            .map_err(|_| storage_unavailable())?
            .into();
        let request = SignableRequest::new(
            Method::PUT.as_str(),
            url.as_str(),
            headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
            SignableBody::UnsignedPayload,
        )
        .map_err(|_| storage_unavailable())?;
        let (signature, _) = sign(request, &parameters)
            .map_err(|_| storage_unavailable())?
            .into_parts();
        url.query_pairs_mut().extend_pairs(signature.params());
        Ok(url)
    }

    /// Signs only fixed-bucket, scope-derived paths. Client identifiers never select an origin.
    fn request(
        &self,
        method: Method,
        key: ObjectKey,
        bytes: &[u8],
        headers: &[(&str, &str)],
    ) -> ProtocolResult<Response> {
        self.request_at(method, OBJECT_PREFIX, key, bytes, headers)
    }

    /// Constructs an object URL from the configured origin and a typed attachment key.
    fn object_url(&self, prefix: &str, key: ObjectKey) -> ProtocolResult<Url> {
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| storage_unavailable())?
            .push(&self.bucket)
            .push(prefix)
            .push(&key.tenant_id.to_string())
            .push(&key.app_id.to_string())
            .push(&key.id.to_string());
        Ok(url)
    }

    /// Signs and sends a request using credentials that remain in the gateway process.
    fn request_at(
        &self,
        method: Method,
        prefix: &str,
        key: ObjectKey,
        bytes: &[u8],
        headers: &[(&str, &str)],
    ) -> ProtocolResult<Response> {
        self.send_signed(method, self.object_url(prefix, key)?, bytes, headers)
    }

    /// Sends a credentialed request to a URL built entirely by the storage adapter.
    fn send_signed(
        &self,
        method: Method,
        url: Url,
        bytes: &[u8],
        headers: &[(&str, &str)],
    ) -> ProtocolResult<Response> {
        let mut settings = s3_signing_settings();
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
        let identity = self.credentials.clone().into();
        let parameters = v4::SigningParams::builder()
            .identity(&identity)
            .region(&self.region)
            .name("s3")
            .time(SystemTime::now())
            .settings(settings)
            .build()
            .map_err(|_| storage_unavailable())?
            .into();
        let signable = SignableRequest::new(
            method.as_str(),
            url.as_str(),
            headers.iter().copied(),
            SignableBody::Bytes(bytes),
        )
        .map_err(|_| storage_unavailable())?;
        let (signature, _) = sign(signable, &parameters)
            .map_err(|_| storage_unavailable())?
            .into_parts();
        let mut request = self.client.request(method, url).body(bytes.to_vec());
        for (name, value) in headers.iter().copied().chain(signature.headers()) {
            let name =
                HeaderName::from_bytes(name.as_bytes()).map_err(|_| storage_unavailable())?;
            let mut value = HeaderValue::from_str(value).map_err(|_| storage_unavailable())?;
            if name == reqwest::header::AUTHORIZATION {
                value.set_sensitive(true);
            }
            request = request.header(name, value);
        }
        request.send().map_err(|_| storage_unavailable())
    }
}

/// Uses S3's single URI encoding and preserves the exact object key path.
fn s3_signing_settings() -> SigningSettings {
    let mut settings = SigningSettings::default();
    settings.percent_encoding_mode = PercentEncodingMode::Single;
    settings.uri_path_normalization_mode = UriPathNormalizationMode::Disabled;
    settings
}
