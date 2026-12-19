//! Public tenant branding, served before authentication for a verified console hostname.

use std::sync::Arc;

use actix_web::{web, HttpRequest};
use mp_contract::{
    server::Handle, PublicTenantBrandingGet, PublicTenantBrandingGetRequest,
    PublicTenantBrandingGetResponse,
};
use mp_kernel::ids::PublicIdKind;
use serde::Deserialize;
#[cfg(feature = "redis-cache")]
use sha2::{Digest, Sha256};

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    i18n::SUPPORTED_LOCALES,
    repository::diesel_impl::tenant_branding::{self, BrandingRecord},
    storage::StorageBackend,
};

use super::mount_method;

#[cfg(feature = "redis-cache")]
const BRANDING_TTL_SECONDS: u64 = 300;
const LOGO_TTL_SECONDS: u64 = 3_600;

/// Dependencies for the public branding route on the PostgreSQL API runtime.
pub(crate) struct TenantBrandingRuntime {
    pool: DbPool,
    storage: Arc<dyn StorageBackend>,
    #[cfg(feature = "redis-cache")]
    cache: Option<mp_infra::cache::CacheClient>,
}

impl TenantBrandingRuntime {
    /// Uses the same configured backing storage as authenticated file downloads.
    #[allow(dead_code)] // The service binary assembles the runtime for its enabled surfaces.
    pub(crate) fn new(pool: DbPool, storage: Arc<dyn StorageBackend>) -> Self {
        Self {
            pool,
            storage,
            #[cfg(feature = "redis-cache")]
            cache: None,
        }
    }

    /// Enables short-lived caching of the public response when Redis is configured.
    #[cfg(feature = "redis-cache")]
    #[allow(dead_code)] // The service binary injects its deployment-scoped cache.
    pub(crate) fn with_cache(mut self, cache: Option<mp_infra::cache::CacheClient>) -> Self {
        self.cache = cache;
        self
    }

    /// Builds public branding from an already verified domain and tenant.
    async fn response(&self, record: BrandingRecord) -> PublicTenantBrandingGetResponse {
        #[cfg(feature = "redis-cache")]
        let mut cache_entry = self.cached_entry(&record).await;
        #[cfg(feature = "redis-cache")]
        if let Some((key, connection)) = cache_entry.as_mut() {
            if let Ok(Some(data)) = connection.get::<Option<Vec<u8>>>(key).await {
                if let Ok(response) = serde_json::from_slice(&data) {
                    return response;
                }
            }
        }

        let logo = record.logo_bucket.as_ref().zip(record.logo_key.as_ref());
        let logo_url = if let Some((bucket, key)) = logo {
            match self
                .storage
                .generate_presigned_download_url(bucket, key, LOGO_TTL_SECONDS)
                .await
            {
                Ok(signed) => signed.url,
                Err(_) => {
                    tracing::warn!("tenant branding logo could not be signed");
                    String::new()
                }
            }
        } else {
            String::new()
        };
        let response = PublicTenantBrandingGetResponse {
            tenant_ref: PublicIdKind::Tenant.encode(record.tenant_id.as_u128()),
            name: record.name,
            primary_color: record.primary_color,
            locales: locales(record.default_locale, record.locales),
            auth_issuer: record
                .issuer_host
                .as_deref()
                .and_then(normalize_domain)
                .map(|host| format!("https://{host}"))
                .unwrap_or_default(),
            logo_url,
        };
        #[cfg(feature = "redis-cache")]
        if logo.is_none() || !response.logo_url.is_empty() {
            if let Some((key, mut connection)) = cache_entry {
                if let Ok(data) = serde_json::to_vec(&response) {
                    let _ = connection
                        .set(&key, &data, Some(BRANDING_TTL_SECONDS))
                        .await;
                }
            }
        }
        response
    }

    /// Keys the cache by the current projection after the active domain has been checked.
    #[cfg(feature = "redis-cache")]
    async fn cached_entry(
        &self,
        record: &BrandingRecord,
    ) -> Option<(String, mp_infra::cache::CacheConnection)> {
        let cache = self.cache.as_ref()?;
        let fingerprint = Sha256::digest(serde_json::to_vec(record).ok()?);
        let key = format!("mp:{}:public-branding:{fingerprint:x}", record.tenant_id);
        let connection = cache.connect().await.ok()?;
        Some((key, connection))
    }
}

/// Mounts the generated public API method using the platform's standard envelope.
pub(super) fn mount(cfg: &mut web::ServiceConfig, scope_prefix: &str) {
    mount_method::<PublicTenantBrandingGet, _>(cfg, scope_prefix, TenantBranding);
}

#[derive(Deserialize)]
struct DomainQuery {
    domain: String,
}

#[derive(Clone, Copy)]
struct TenantBranding;

impl Handle<PublicTenantBrandingGet> for TenantBranding {
    type Error = JsonApiError;

    /// Returns the branding of one active console domain without an authenticated session.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        _body: PublicTenantBrandingGetRequest,
    ) -> Result<PublicTenantBrandingGetResponse, JsonApiError> {
        let query = web::Query::<DomainQuery>::from_query(request.query_string())
            .map_err(|_| JsonApiError::invalid_fields(&[("domain", "invalid")]))?;
        let domain = normalize_domain(&query.domain)
            .ok_or_else(|| JsonApiError::invalid_fields(&[("domain", "invalid")]))?;
        let runtime = request
            .app_data::<web::Data<TenantBrandingRuntime>>()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        let record = tenant_branding::find(runtime.pool.clone(), domain)
            .await
            .map_err(|error| {
                tracing::error!(%error, "tenant branding lookup failed");
                JsonApiError::new(ErrorCode::ServiceUnavailable)
            })?
            .ok_or_else(|| JsonApiError::new(ErrorCode::TenantNotFound))?;
        Ok(runtime.response(record).await)
    }
}

/// Accepts hostnames, including normalized ASCII IDN labels, without ports or URL syntax.
fn normalize_domain(value: &str) -> Option<String> {
    let value = value.trim();
    let domain = value
        .strip_suffix('.')
        .unwrap_or(value)
        .to_ascii_lowercase();
    let valid = domain.len() <= 253
        && domain.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
        });
    valid.then_some(domain)
}

/// Restricts enabled locales to built-in translations, putting the tenant default first.
fn locales(default_locale: String, configured: Vec<Option<String>>) -> Vec<String> {
    let mut result = Vec::new();
    for locale in std::iter::once(default_locale).chain(configured.into_iter().flatten()) {
        if SUPPORTED_LOCALES.contains(&locale.as_str()) && !result.contains(&locale) {
            result.push(locale);
        }
    }
    if result.is_empty() {
        result.push(crate::i18n::DEFAULT_LOCALE.to_owned());
    }
    result
}
