//! Signed distribution query runtime and authoritative result assembly.

use std::{collections::HashMap, sync::Arc};

use actix_web::{web, HttpMessage, HttpRequest};
use mp_contract::{
    server::Handle, DistSearch, DistSearchRequest, DistSearchResponse, DistSearchResponseItems,
    DistSearchResponseItemsHighlight,
};
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    middleware::TenantContext,
    pagination::{CursorCodec, CursorPosition, DEFAULT_LIMIT},
    repository::{
        diesel_impl::distribution_search::{self, SearchSettings, VisibleRelease},
        RepositoryError,
    },
    search::{
        filter_builder::{AllowedField, FilterBuilder},
        models::{SearchRequest, SortBy, SortDirection},
        query::MiniAppSearch,
    },
    storage::StorageBackend,
};

use super::{console_queries::highlight, HostContext};

const CURSOR_PURPOSE: &[u8] = b"dist.search";
const ICON_TTL_SECONDS: u64 = 3600;

/// Serving dependencies for the host-signed search method.
#[derive(Clone)]
pub struct DistSearchRuntime(Option<Arc<Dependencies>>);

struct Dependencies {
    pool: DbPool,
    search: Arc<MiniAppSearch>,
    storage: Arc<dyn StorageBackend>,
    locales: Vec<String>,
}

impl DistSearchRuntime {
    /// Shares the process search client and the locale list used by the projection worker.
    pub fn new(
        pool: DbPool,
        search: Arc<MiniAppSearch>,
        storage: Arc<dyn StorageBackend>,
        locales: Vec<String>,
    ) -> Self {
        Self(Some(Arc::new(Dependencies {
            pool,
            search,
            storage,
            locales,
        })))
    }

    /// Registers the route in the catalog inspector without serving dependencies.
    pub(crate) fn offline() -> Self {
        Self(None)
    }
}

impl Handle<DistSearch> for DistSearchRuntime {
    type Error = JsonApiError;

    /// Uses the verified host and tenant to select candidates and authorize their current releases.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        query: DistSearchRequest,
    ) -> Result<DistSearchResponse, Self::Error> {
        let deps = self.0.as_ref().ok_or_else(unavailable)?;
        let (tenant, host) = {
            let extensions = request.extensions();
            let tenant = extensions.get::<TenantContext>().ok_or_else(unavailable)?;
            let host = extensions.get::<HostContext>().ok_or_else(unavailable)?;
            (tenant.tenant_id, host.host_app_id)
        };
        let pool = deps.pool.clone();
        let settings = database(
            web::block(move || {
                let mut conn = pool.get()?;
                distribution_search::settings(&mut conn, tenant, host)
            })
            .await,
        )?;
        if settings.tier == "none" {
            return Err(JsonApiError::new(ErrorCode::SearchDisabled));
        }
        let locale = select_locale(&settings, &deps.locales, query.lang.as_deref(), &query.q);
        let limit = usize::try_from(query.limit.unwrap_or(i64::from(DEFAULT_LIMIT)))
            .map_err(|_| JsonApiError::new(ErrorCode::InvalidParams))?;
        let cursor = request
            .app_data::<web::Data<CursorCodec>>()
            .ok_or_else(unavailable)?
            .scoped(&[
                CURSOR_PURPOSE,
                tenant.as_bytes(),
                host.as_bytes(),
                query.q.as_bytes(),
                locale.as_bytes(),
                settings.default_locale.as_bytes(),
                settings.tier.as_bytes(),
                &(limit as u64).to_be_bytes(),
            ]);
        let now = chrono::Utc::now().timestamp();
        let page = cursor_page(&cursor, query.cursor.as_deref(), now)?;
        let mut engine_query =
            search_request(&query.q, tenant, host, &settings, &deps.locales, &locale)?;
        engine_query.page = page;
        engine_query.per_page = limit;
        engine_query.hybrid_search = settings.tier == "vector";
        let result = deps
            .search
            .distribution(&engine_query)
            .await
            .map_err(JsonApiError::new)?;

        let consumed = result.hits.len();
        let next_cursor = (consumed > 0
            && page < i32::MAX as usize
            && (page - 1) * limit + consumed < result.total_hits)
            .then(|| {
                cursor.encode(
                    &CursorPosition {
                        sort_key: (page + 1).to_string(),
                        id: String::new(),
                    },
                    now,
                )
            });
        let candidates: Vec<_> = result
            .hits
            .iter()
            .filter_map(|hit| Uuid::parse_str(hit.get("id")?.as_str()?).ok())
            .collect();
        let keys = candidates.clone();
        let pool = deps.pool.clone();
        let releases = database(
            web::block(move || {
                let mut conn = pool.get()?;
                distribution_search::visible_releases(
                    &mut conn,
                    tenant,
                    host,
                    &keys,
                    &locale,
                    &settings.default_locale,
                )
            })
            .await,
        )?;
        let mut releases: HashMap<_, _> = releases.into_iter().map(|row| (row.id, row)).collect();
        let mut items = Vec::with_capacity(releases.len());
        for candidate in candidates {
            if let Some(release) = releases.remove(&candidate) {
                items.push(public_result(deps.storage.as_ref(), release, &query.q).await?);
            }
        }
        tracing::debug!(%tenant, %host, page, consumed, returned = items.len(), "resolved signed search page");
        Ok(DistSearchResponse { items, next_cursor })
    }
}

/// Selects an indexed language's locale for the current query and translated display name.
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
fn select_locale(
    settings: &SearchSettings,
    locales: &[String],
    explicit: Option<&str>,
    keyword: &str,
) -> String {
    use crate::search::multilingual::locale_language;

    if settings.tier == "keyword" {
        return settings.default_locale.clone();
    }
    if let Some(locale) = explicit.and_then(|requested| {
        locales
            .iter()
            .find(|locale| locale.eq_ignore_ascii_case(requested))
    }) {
        return locale.clone();
    }
    let language = match explicit {
        Some(locale) => locale_language(locale).ok(),
        None => crate::search::multilingual::detector::detect_language(keyword),
    };
    if language == locale_language(&settings.default_locale).ok() {
        return settings.default_locale.clone();
    }
    locales
        .iter()
        .find(|locale| language == locale_language(locale).ok())
        .cloned()
        .unwrap_or_else(|| settings.default_locale.clone())
}

/// Resolves the stored locale without loading an engine in distribution-only builds.
#[cfg(not(any(feature = "search-typesense", feature = "search-meilisearch")))]
fn select_locale(
    settings: &SearchSettings,
    _locales: &[String],
    _explicit: Option<&str>,
    _keyword: &str,
) -> String {
    settings.default_locale.clone()
}

/// Builds a search-engine request whose filter and language fields come from verified scope.
fn search_request(
    keyword: &str,
    tenant: Uuid,
    host: Uuid,
    settings: &SearchSettings,
    locales: &[String],
    locale: &str,
) -> Result<SearchRequest, JsonApiError> {
    let filter = FilterBuilder::new(tenant)
        .and_eq(AllowedField::Listing, "listed")
        .and_then(|filter| filter.and_eq(AllowedField::HostAppIds, &host.to_string()))
        .map_err(JsonApiError::new)?;
    let request = SearchRequest::new("", keyword).with_filter(filter);
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    let request = request
        .with_localized_fields(&settings.default_locale, locales)
        .map_err(|error| JsonApiError::new(ErrorCode::from(&error)))?;
    #[cfg(not(any(feature = "search-typesense", feature = "search-meilisearch")))]
    let _ = (settings, locales);
    let mut request = request;
    request.language = Some(locale.to_owned());
    request.sort_by = Some(
        ["_text_match", "launch_30d"]
            .into_iter()
            .map(|field| SortBy {
                field: field.into(),
                direction: SortDirection::Desc,
            })
            .collect(),
    );
    Ok(request)
}

/// Validates the page number stored in a scoped, time-limited cursor.
fn cursor_page(codec: &CursorCodec, cursor: Option<&str>, now: i64) -> Result<usize, JsonApiError> {
    let Some(cursor) = cursor else { return Ok(1) };
    codec
        .decode(cursor, now)?
        .sort_key
        .parse()
        .ok()
        .filter(|page| (2..=i32::MAX as usize).contains(page))
        .ok_or_else(|| JsonApiError::new(ErrorCode::CursorExpired))
}

/// Assembles a result from the confirmed release and signs only its current icon.
async fn public_result(
    storage: &dyn StorageBackend,
    release: VisibleRelease,
    keyword: &str,
) -> Result<DistSearchResponseItems, JsonApiError> {
    let icon_url = match (release.icon_bucket, release.icon_id) {
        (Some(bucket), Some(id)) => Some(
            storage
                .generate_presigned_download_url(&bucket, &id, ICON_TTL_SECONDS)
                .await
                .map_err(|_| unavailable())?
                .url,
        ),
        _ => None,
    };
    let highlight = highlight(&release.name, keyword)
        .map(|(text, matched)| DistSearchResponseItemsHighlight { text, matched })
        .collect();
    Ok(DistSearchResponseItems {
        app_id: release.app_id,
        category: release.category,
        name: release.name,
        icon_url,
        version_code: release.version_code,
        highlight,
    })
}

/// Preserves the dependency error contract while keeping SQL details in service diagnostics.
fn database<T>(
    result: Result<Result<T, RepositoryError>, actix_web::error::BlockingError>,
) -> Result<T, JsonApiError> {
    let result = result.map_err(|_| unavailable())?;
    result.map_err(|error| {
        tracing::warn!(kind = ?std::mem::discriminant(&error), "distribution search database read failed");
        unavailable()
    })
}

/// Standard dependency error for the guarded distribution route.
fn unavailable() -> JsonApiError {
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A continuation expires on the shared cursor clock without restarting the page scan.
    #[test]
    fn should_reject_a_distribution_cursor_when_its_ttl_elapses() {
        let codec = CursorCodec::from_server_secret(b"test secret").scoped(&[CURSOR_PURPOSE]);
        let issued_at = 1_000_000;
        let encoded = codec.encode(
            &CursorPosition {
                sort_key: "2".into(),
                id: String::new(),
            },
            issued_at,
        );
        assert_eq!(
            cursor_page(&codec, Some(&encoded), issued_at + 24 * 3600).unwrap(),
            2
        );
        let expired = cursor_page(&codec, Some(&encoded), issued_at + 24 * 3600 + 1).unwrap_err();
        assert_eq!(expired.code, ErrorCode::CursorExpired);
    }
}
