//! Distribution manifest endpoint and its catalog response.

use std::{sync::Arc, time::Duration};

use actix_web::{
    http::header::{self, HeaderValue},
    web, HttpMessage, HttpRequest, HttpResponse, ResponseError,
};
use mp_contract::{
    server::{mount_scoped, Handle, Wrap},
    DistManifestGet, DistManifestGetRequest,
};
use mp_miniapp::distribution::DiminaVersion;
use serde::Serialize;
use uuid::Uuid;

use crate::{
    config::DistConfig,
    errors::{ErrorCode, JsonApiError},
    i18n::negotiation::{match_accept_language, match_tag},
    middleware::{rate_limit::dist_rate_limit::DistRateLimit, TenantContext},
    monitoring::SystemMetrics,
    repository::diesel_impl::release_snapshot::ReleaseSnapshot,
    security::kms::KmsEnvelope,
    services::{
        manifest_release::{
            check_manifest_visibility, compatible_manifest_slot, select_manifest_slot,
        },
        snapshot_reader::SnapshotReader,
    },
    storage::{CdnSigner, ObjectKey, StorageBackend},
};

use super::{
    credentials::{observe_manifest_token_rejection, CredentialKind, WithCredential},
    manifest_token::{ManifestDeviceContext, ManifestTokenVerifier},
    Envelope,
};

const PACKAGE_TTL: Duration = Duration::from_secs(600);
const WEB_PREFIX_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Collaborators shared by the production distribution scope.
pub struct ManifestRuntime {
    verifier: Arc<ManifestTokenVerifier>,
    snapshots: SnapshotReader,
    signer: CdnSigner,
    metrics: Arc<SystemMetrics>,
    #[cfg(feature = "redis-cache")]
    redis: Option<crate::services::dimina_version::DiminaVersionCache>,
}

impl ManifestRuntime {
    /// Build the endpoint with its request-scoped verifier, snapshot reader and delivery signer.
    pub fn new(
        verifier: ManifestTokenVerifier,
        snapshots: SnapshotReader,
        signer: CdnSigner,
        metrics: Arc<SystemMetrics>,
    ) -> Self {
        Self {
            verifier: Arc::new(verifier),
            snapshots,
            signer,
            metrics,
            #[cfg(feature = "redis-cache")]
            redis: None,
        }
    }

    /// Enable lookup for the device's last reported runtime version.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: mp_infra::cache::CacheClient) -> Self {
        self.redis = Some(crate::services::dimina_version::DiminaVersionCache::new(
            client,
        ));
        self
    }

    /// Read only the version previously recorded for the authenticated device.
    async fn reported_dimina(&self, device_key_id: Uuid) -> Option<DiminaVersion> {
        #[cfg(feature = "redis-cache")]
        if let Some(redis) = &self.redis {
            if let Ok(Some(version)) = redis.read(device_key_id).await {
                return Some(version);
            }
        }
        #[cfg(not(feature = "redis-cache"))]
        let _ = device_key_id;

        self.metrics.record_dimina_version_missing();
        None
    }
}

/// Open the configured CDN signer, or use the existing origin account for package downloads.
pub async fn delivery_signer(
    config: &DistConfig,
    origin: Arc<dyn StorageBackend>,
    kms: Option<&dyn KmsEnvelope>,
) -> std::io::Result<CdnSigner> {
    use std::io::{Error, ErrorKind};
    match (
        config.manifest_cdn_base.as_deref(),
        config.cdn_sign_key_ref.as_deref(),
        config.cdn_sign_key_envelope_file.as_deref(),
    ) {
        (None, None, None) if !config.package_bucket.trim().is_empty() => Ok(
            CdnSigner::from_storage(origin, config.package_bucket.clone()),
        ),
        (Some(base), Some(key_ref), Some(path)) => {
            let kms = kms.ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidInput,
                    "manifest CDN requires a KMS provider",
                )
            })?;
            let envelope = tokio::fs::read(path).await.map_err(|error| {
                Error::new(error.kind(), "cannot read manifest CDN key envelope")
            })?;
            CdnSigner::from_kms(base, kms, key_ref, &envelope)
                .await
                .map_err(|_| Error::new(ErrorKind::InvalidInput, "cannot open manifest CDN signer"))
        }
        _ => Err(Error::new(
            ErrorKind::InvalidInput,
            "incomplete manifest delivery configuration",
        )),
    }
}

/// Mount the manifest's generated catalog handler in the distribution scope.
pub fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped::<DistManifestGet, _, _>(cfg, prefix, ManifestEndpoint, ManifestEnvelope);
}

#[derive(Clone, Copy)]
struct ManifestEndpoint;

impl Handle<DistManifestGet> for ManifestEndpoint {
    type Error = ManifestError;

    /// Authenticate the catalog request before forwarding it to release selection.
    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: DistManifestGetRequest,
    ) -> Result<serde_json::Value, Self::Error> {
        let Some(runtime) = req.app_data::<web::Data<ManifestRuntime>>().cloned() else {
            let error = if CredentialKind::ManifestToken.is_present(&req) {
                unavailable("runtime")
            } else {
                JsonApiError::manifest_token_invalid("invalid")
            };
            observe_manifest_token_rejection(&req, &error);
            return Err(ManifestError(error));
        };
        let verifier = runtime.verifier.clone();
        if let Some(limiter) = req.app_data::<web::Data<DistRateLimit>>().cloned() {
            DistRateLimit::check_ip(limiter, &req)
                .await
                .map_err(ManifestError)?;
        }
        WithCredential::new(AuthenticatedManifest(runtime), verifier)
            .handle(req, path, body)
            .await
            .map_err(ManifestError)
    }
}

#[derive(Clone)]
struct AuthenticatedManifest(web::Data<ManifestRuntime>);

impl Handle<DistManifestGet> for AuthenticatedManifest {
    type Error = JsonApiError;

    /// Select a release and render a manifest from the authenticated tenant and device.
    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        _: DistManifestGetRequest,
    ) -> Result<serde_json::Value, Self::Error> {
        let app_id = path
            .into_iter()
            .next()
            .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?;
        let (tenant, host, device_id, device_hash, is_web, requires_entry_path) = {
            let extensions = req.extensions();
            let tenant = extensions
                .get::<TenantContext>()
                .ok_or_else(|| unavailable("tenant context"))?;
            let device = extensions
                .get::<ManifestDeviceContext>()
                .ok_or_else(|| unavailable("device context"))?;
            (
                tenant.clone(),
                device.host_app_id,
                device.device_key_id,
                device.device_hash,
                device.platform.as_deref() == Some("web"),
                matches!(device.platform.as_deref(), Some("ios" | "harmony")),
            )
        };
        if let Some(limiter) = req.app_data::<web::Data<DistRateLimit>>().cloned() {
            DistRateLimit::check_credentials(limiter, &req, host).await?;
        }
        if tenant.tenant_status == "suspended" {
            return Err(JsonApiError::new(ErrorCode::MiniAppDelisted));
        }
        let snapshot = self
            .0
            .snapshots
            .read_manifest(&tenant, app_id.clone())
            .await
            .map_err(|_| unavailable("snapshot"))?
            .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?;
        check_manifest_visibility(&snapshot, host)?;
        let selected = select_manifest_slot(&snapshot, &device_hash)?;
        let reported = self.0.reported_dimina(device_id).await;
        let slot = compatible_manifest_slot(&snapshot, selected, reported.as_ref())?;
        let path = if requires_entry_path {
            if slot.entry_path.is_empty() {
                return Err(unavailable("release entry path"));
            }
            slot.entry_path.as_str()
        } else {
            ""
        };
        let key =
            ObjectKey::stored_package(&slot.storage_key, snapshot.tenant_id, snapshot.miniapp_id)
                .ok_or_else(|| unavailable("package key"))?;
        let web_base_url = if is_web {
            let prefix = key
                .web_prefix()
                .ok_or_else(|| unavailable("package prefix"))?;
            Some(
                self.0
                    .signer
                    .sign_prefix(&prefix, WEB_PREFIX_TTL)
                    .map_err(|_| unavailable("web prefix signing"))?
                    .url,
            )
        } else {
            None
        };
        let package_url = self
            .0
            .signer
            .sign(&key, PACKAGE_TTL)
            .await
            .map_err(|_| unavailable("package signing"))?
            .url;

        tracing::debug!(
            miniapp_id = %snapshot.miniapp_id,
            version_code = slot.version_code,
            is_web,
            "distribution manifest served"
        );
        let response = Manifest {
            schema_version: 1,
            app_id: &app_id,
            name: localized_name(&req, &snapshot),
            path,
            version_code: slot.version_code,
            version_name: &slot.version_name,
            package_url,
            sha256: &slot.sha256,
            size: slot.size,
            min_dimina: slot.min_dimina.as_ref().map(ToString::to_string),
            capabilities: &snapshot.capabilities,
            scopes: &snapshot.approved_scopes,
            web_base_url,
        };
        serde_json::to_value(response).map_err(|_| unavailable("response"))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest<'a> {
    #[serde(rename = "schema_version")]
    schema_version: u8,
    app_id: &'a str,
    name: &'a str,
    path: &'a str,
    version_code: i64,
    version_name: &'a str,
    package_url: String,
    sha256: &'a str,
    size: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_dimina: Option<String>,
    capabilities: &'a [String],
    scopes: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    web_base_url: Option<String>,
}

/// Match the requested name against translations actually present on the app.
fn localized_name<'a>(req: &HttpRequest, snapshot: &'a ReleaseSnapshot) -> &'a str {
    let mut supported: Vec<_> = snapshot.i18n_names.keys().map(String::as_str).collect();
    supported.sort_unstable();
    let query_lang = url::form_urlencoded::parse(req.query_string().as_bytes())
        .find(|(key, _)| key == "lang")
        .and_then(|(_, lang)| match_tag(&lang, &supported));
    let locale = query_lang
        .or_else(|| {
            let header = req.headers().get(header::ACCEPT_LANGUAGE)?.to_str().ok()?;
            match_accept_language(header, &supported)
        })
        .or_else(|| match_tag(&snapshot.default_locale, &supported));
    locale
        .as_ref()
        .and_then(|locale| snapshot.i18n_names.get(locale))
        .map_or(&snapshot.default_name, String::as_str)
}

/// Report the failing stage with no request path, token or signed URL.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "manifest dependency unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}

#[derive(Debug, thiserror::Error)]
#[error(transparent)]
struct ManifestError(JsonApiError);

impl ResponseError for ManifestError {
    /// Preserve the application status code.
    fn status_code(&self) -> actix_web::http::StatusCode {
        self.0.status_code()
    }

    /// Keep authentication and release errors out of shared HTTP caches.
    fn error_response(&self) -> HttpResponse {
        no_store(self.0.error_response())
    }
}

#[derive(Clone, Copy)]
struct ManifestEnvelope;

impl Wrap for ManifestEnvelope {
    /// Write the catalog success envelope with the manifest cache policy.
    fn wrap<T: Serialize>(&self, value: T) -> HttpResponse {
        no_store(Envelope.wrap(value))
    }

    /// Write the validation envelope with the same cache policy.
    fn invalid_input(&self, reason: String) -> HttpResponse {
        no_store(Envelope.invalid_input(reason))
    }
}

/// Apply the manifest cache policy without changing other catalog methods.
fn no_store(mut response: HttpResponse) -> HttpResponse {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
