//! Serving handlers for the authenticated developer and tenant search routes.

use std::sync::Arc;

use actix_web::{web, HttpMessage, HttpRequest};
use mp_contract::{
    server::Handle, DevSearch, DevSearchRequest, DevSearchRequestType, DevSearchResponse,
    DevSearchResponseItems, DevSearchResponseItemsAppHighlight,
    DevSearchResponseItemsVersionHighlight, DevSearchResponsePagination, Surface, TenantSearch,
    TenantSearchRequest, TenantSearchRequestType, TenantSearchResponse, TenantSearchResponseItems,
    TenantSearchResponseItemsAppHighlight, TenantSearchResponseItemsOrgHighlight,
    TenantSearchResponseItemsVersionHighlight, TenantSearchResponsePagination,
};
use mp_kernel::ids::PublicIdKind;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    middleware::TenantContext,
    pagination::DEFAULT_PAGE_SIZE,
    search::{
        filter_builder::{AllowedField, FilterBuilder},
        models::{SearchRequest, SearchResponse},
        query::{ConsoleSearchPage, MiniAppSearch},
    },
    search_index::IndexKind,
};

use super::{mount_dev_with_pool, mount_tenant, DeveloperSearchScope, PermissionChecker};

/// Console search dependencies initialized at server startup.
#[derive(Clone)]
pub struct ConsoleSearchRuntime {
    deps: Option<Arc<ConsoleSearchDependencies>>,
}

struct ConsoleSearchDependencies {
    pool: DbPool,
    search: Arc<MiniAppSearch>,
}

impl ConsoleSearchRuntime {
    /// Uses the serving pool and the process's configured search client.
    pub fn new(pool: DbPool, search: Arc<MiniAppSearch>) -> Self {
        Self {
            deps: Some(Arc::new(ConsoleSearchDependencies { pool, search })),
        }
    }

    /// Allows route registration for `mp-server routes` before opening serving dependencies.
    pub(crate) fn offline() -> Self {
        Self { deps: None }
    }

    /// Registers only the catalog method belonging to this console surface.
    pub fn mount(
        &self,
        cfg: &mut web::ServiceConfig,
        surface: Surface,
        prefix: &str,
        permissions: Arc<dyn PermissionChecker>,
    ) {
        match surface {
            Surface::Dev => mount_dev_with_pool(
                cfg,
                prefix,
                self.deps.as_ref().map(|deps| deps.pool.clone()),
                permissions,
                self.clone(),
            ),
            Surface::Tenant => mount_tenant(cfg, prefix, permissions, self.clone()),
            _ => {}
        }
    }

    /// Sends a typed search with the filter derived from the request's authorized scope.
    async fn page(
        &self,
        kind: IndexKind,
        keyword: &str,
        page: Option<i64>,
        per_page: Option<i64>,
        filter: FilterBuilder,
    ) -> Result<ConsoleSearchPage, JsonApiError> {
        let deps = self
            .deps
            .as_ref()
            .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
        let mut request = SearchRequest::new("", keyword).with_filter(filter);
        request.page = usize::try_from(page.unwrap_or(1))
            .map_err(|_| JsonApiError::new(ErrorCode::InvalidParams))?;
        request.per_page = usize::try_from(per_page.unwrap_or(i64::from(DEFAULT_PAGE_SIZE)))
            .map_err(|_| JsonApiError::new(ErrorCode::InvalidParams))?;
        deps.search
            .console_index(&deps.pool, kind, &request)
            .await
            .map_err(JsonApiError::new)
    }
}

impl Handle<DevSearch> for ConsoleSearchRuntime {
    type Error = JsonApiError;

    /// Exposes only apps and versions in organizations supplied by the membership guard.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        query: DevSearchRequest,
    ) -> Result<DevSearchResponse, Self::Error> {
        let scope = request
            .extensions()
            .get::<DeveloperSearchScope>()
            .cloned()
            .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
        let organizations: Vec<_> = scope.org_ids.iter().map(Uuid::to_string).collect();
        let references: Vec<_> = organizations.iter().map(String::as_str).collect();
        let filter = FilterBuilder::new(scope.tenant_id)
            .and_any_of(AllowedField::OrgId, &references)
            .map_err(JsonApiError::new)?;
        let kind = match query.r#type {
            DevSearchRequestType::Apps => IndexKind::MiniApps,
            DevSearchRequestType::Versions => IndexKind::Versions,
        };
        let page = self
            .page(kind, &query.q, query.page, query.page_size, filter)
            .await?;
        let pagination = page_metadata(&page.result)?;
        let items = match query.r#type {
            DevSearchRequestType::Apps => {
                map_hits(page.result, |hit: AppHit| DevSearchResponseItems::App {
                    app_id: hit.app_id,
                    highlight: highlight(&hit.name, &query.q)
                        .map(|(text, matched)| DevSearchResponseItemsAppHighlight { text, matched })
                        .collect(),
                    name: hit.name,
                })
            }
            DevSearchRequestType::Versions => map_hits(page.result, |hit: VersionHit| {
                DevSearchResponseItems::Version {
                    version_id: PublicIdKind::Version.encode(hit.id.as_u128()),
                    app_id: hit.app_id,
                    highlight: highlight(&hit.version_name, &query.q)
                        .map(|(text, matched)| DevSearchResponseItemsVersionHighlight {
                            text,
                            matched,
                        })
                        .collect(),
                    version_code: hit.version_code,
                    name: hit.version_name,
                }
            }),
        }?;
        Ok(DevSearchResponse {
            items,
            fallback: page.fallback,
            pagination: DevSearchResponsePagination {
                estimated: None,
                page: pagination.page,
                page_size: pagination.page_size,
                total: pagination.total,
                total_pages: pagination.total_pages,
            },
        })
    }
}

impl Handle<TenantSearch> for ConsoleSearchRuntime {
    type Error = JsonApiError;

    /// Queries only the tenant in the authenticated console context.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        query: TenantSearchRequest,
    ) -> Result<TenantSearchResponse, Self::Error> {
        let tenant = request
            .extensions()
            .get::<TenantContext>()
            .map(|scope| scope.tenant_id)
            .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied))?;
        let kind = match query.r#type {
            TenantSearchRequestType::Apps => IndexKind::MiniApps,
            TenantSearchRequestType::Versions => IndexKind::Versions,
            TenantSearchRequestType::Orgs => IndexKind::Orgs,
        };
        let page = self
            .page(
                kind,
                &query.q,
                query.page,
                query.page_size,
                FilterBuilder::new(tenant),
            )
            .await?;
        let pagination = page_metadata(&page.result)?;
        let items = match query.r#type {
            TenantSearchRequestType::Apps => {
                map_hits(page.result, |hit: AppHit| TenantSearchResponseItems::App {
                    app_id: hit.app_id,
                    highlight: highlight(&hit.name, &query.q)
                        .map(|(text, matched)| TenantSearchResponseItemsAppHighlight {
                            text,
                            matched,
                        })
                        .collect(),
                    name: hit.name,
                })
            }
            TenantSearchRequestType::Versions => map_hits(page.result, |hit: VersionHit| {
                TenantSearchResponseItems::Version {
                    version_id: PublicIdKind::Version.encode(hit.id.as_u128()),
                    app_id: hit.app_id,
                    highlight: highlight(&hit.version_name, &query.q)
                        .map(
                            |(text, matched)| TenantSearchResponseItemsVersionHighlight {
                                text,
                                matched,
                            },
                        )
                        .collect(),
                    version_code: hit.version_code,
                    name: hit.version_name,
                }
            }),
            TenantSearchRequestType::Orgs => {
                map_hits(page.result, |hit: OrgHit| TenantSearchResponseItems::Org {
                    org_id: hit.org_ref,
                    highlight: highlight(&hit.name, &query.q)
                        .map(|(text, matched)| TenantSearchResponseItemsOrgHighlight {
                            text,
                            matched,
                        })
                        .collect(),
                    name: hit.name,
                })
            }
        }?;
        Ok(TenantSearchResponse {
            items,
            fallback: page.fallback,
            pagination: TenantSearchResponsePagination {
                estimated: None,
                page: pagination.page,
                page_size: pagination.page_size,
                total: pagination.total,
                total_pages: pagination.total_pages,
            },
        })
    }
}

#[derive(Deserialize)]
struct AppHit {
    app_id: String,
    name: String,
}

#[derive(Deserialize)]
struct VersionHit {
    id: Uuid,
    app_id: String,
    version_name: String,
    version_code: Option<i64>,
}

#[derive(Deserialize)]
struct OrgHit {
    org_ref: String,
    name: String,
}

/// Maps only the public fields from engine or database results.
fn map_hits<T: serde::de::DeserializeOwned, Item>(
    page: SearchResponse,
    map: impl Fn(T) -> Item,
) -> Result<Vec<Item>, JsonApiError> {
    page.hits
        .into_iter()
        .map(|value| {
            serde_json::from_value(value).map(&map).map_err(|_| {
                tracing::warn!("search hit failed public DTO validation");
                JsonApiError::new(ErrorCode::SearchUnavailable)
            })
        })
        .collect()
}

struct PageMetadata {
    page: i64,
    page_size: i64,
    total: i64,
    total_pages: i64,
}

/// Uses the page size applied by the backend, including the PostgreSQL fallback cap.
fn page_metadata(page: &SearchResponse) -> Result<PageMetadata, JsonApiError> {
    let count =
        |value| i64::try_from(value).map_err(|_| JsonApiError::new(ErrorCode::SearchUnavailable));
    Ok(PageMetadata {
        page: count(page.page)?,
        page_size: count(page.per_page)?,
        total: count(page.total_hits)?,
        total_pages: count(page.total_hits.div_ceil(page.per_page))?,
    })
}

/// Marks a literal name match as text segments without returning markup from the search engine.
pub(super) fn highlight<'a>(
    name: &'a str,
    keyword: &str,
) -> impl Iterator<Item = (String, bool)> + 'a {
    let keyword_len = keyword.len();
    let hit = (!keyword.is_empty())
        .then(|| {
            name.as_bytes()
                .windows(keyword.len())
                .position(|part| part.eq_ignore_ascii_case(keyword.as_bytes()))
        })
        .flatten();
    hit.into_iter().flat_map(move |start| {
        let end = start + keyword_len;
        [
            (name.get(..start), false),
            (name.get(start..end), true),
            (name.get(end..), false),
        ]
        .into_iter()
        .filter_map(|(text, matched)| {
            text.filter(|text| !text.is_empty())
                .map(|text| (text.to_owned(), matched))
        })
    })
}
