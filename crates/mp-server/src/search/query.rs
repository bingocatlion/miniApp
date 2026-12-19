//! Keyword search for mini-app console and distribution callers.

use crate::{db::DbPool, errors::ErrorCode, search_index::IndexKind};

use super::{
    config::SearchBackend,
    fallback,
    filter_builder::FilterBuilder,
    metrics,
    models::{SearchRequest, SearchResponse},
};
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
use {super::client::SearchClient, std::sync::Arc};

/// Mini-app keyword search with surface-specific availability rules.
pub struct MiniAppSearch {
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    engine: Option<(String, Arc<SearchClient>)>,
}

/// Console response with the backend used to serve the page.
#[derive(Debug, serde::Serialize)]
pub struct ConsoleSearchPage {
    #[serde(flatten)]
    pub result: SearchResponse,
    pub fallback: bool,
}

impl MiniAppSearch {
    /// Creates a query service with external search disabled.
    pub fn disabled() -> Self {
        Self {
            #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
            engine: None,
        }
    }

    /// Uses the runtime search client and its tenant index prefix.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    pub fn with_engine(index_prefix: impl Into<String>, client: Arc<SearchClient>) -> Self {
        Self {
            engine: Some((index_prefix.into(), client)),
        }
    }

    /// Executes a console search with PostgreSQL available as a fallback.
    pub async fn console(
        &self,
        pool: &DbPool,
        request: &SearchRequest,
    ) -> Result<ConsoleSearchPage, ErrorCode> {
        self.console_index(pool, IndexKind::MiniApps, request).await
    }

    /// Queries the selected console projection, retaining the same tenant and member scope in PostgreSQL.
    pub async fn console_index(
        &self,
        pool: &DbPool,
        kind: IndexKind,
        request: &SearchRequest,
    ) -> Result<ConsoleSearchPage, ErrorCode> {
        let (result, fallback) = match self.engine_page(kind, request, false).await {
            Err(ErrorCode::SearchDisabled | ErrorCode::SearchUnavailable) => {
                let scope = validate(request, false)?;
                let result = fallback::keyword(
                    pool,
                    kind,
                    scope.tenant_id(),
                    request.query.trim().to_owned(),
                    scope.postgres_conditions(),
                    request.page as i32,
                    request.per_page as i32,
                )
                .await;
                (result, true)
            }
            result => (result, false),
        };
        self.observe_query("console", fallback, &result);
        result.map(|result| ConsoleSearchPage { result, fallback })
    }

    /// Executes a distribution search using only the external engine.
    pub async fn distribution(&self, request: &SearchRequest) -> Result<SearchResponse, ErrorCode> {
        let result = self.engine_page(IndexKind::MiniApps, request, true).await;
        self.observe_query("dist", false, &result);
        result
    }

    /// Counts each backend query or fallback once, excluding requests rejected before search.
    fn observe_query(
        &self,
        surface: &'static str,
        fallback: bool,
        result: &Result<SearchResponse, ErrorCode>,
    ) {
        if matches!(
            result,
            Err(ErrorCode::InvalidParams | ErrorCode::SearchDisabled)
        ) {
            return;
        }
        #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
        let engine = self
            .engine
            .as_ref()
            .map_or("none", |(_, client)| client.backend_name());
        #[cfg(not(any(feature = "search-typesense", feature = "search-meilisearch")))]
        let engine = "none";
        metrics::record_query(surface, engine, fallback);
    }

    /// Derives the engine alias from the bound tenant before issuing a keyword query.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    async fn engine_page(
        &self,
        kind: IndexKind,
        request: &SearchRequest,
        allow_hybrid: bool,
    ) -> Result<SearchResponse, ErrorCode> {
        let (prefix, client) = self.engine.as_ref().ok_or(ErrorCode::SearchDisabled)?;
        let scope = validate(request, allow_hybrid)?;
        let mut request = request.clone();
        request.index_name = kind.alias(prefix, scope.tenant_id());
        request.query = request.query.trim().to_owned();
        let request = match kind {
            IndexKind::MiniApps => request,
            IndexKind::Versions => request.with_keyword_fields(&["version_name", "app_name"]),
            IndexKind::Orgs => request.with_keyword_fields(&["name", "org_ref"]),
        };
        let result = if request.hybrid_search {
            client.search_vector_projection(&request).await
        } else {
            client.search(&request).await
        }
        .map_err(|error| ErrorCode::from(&error))?;
        if kind == IndexKind::Versions
            && result.hits.iter().any(|hit| {
                hit.get("org_id")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|org| uuid::Uuid::parse_str(org).ok())
                    .is_none()
            })
        {
            tracing::debug!(tenant_id = %scope.tenant_id(), "version projection requires a rebuild");
            return Err(ErrorCode::SearchUnavailable);
        }
        tracing::debug!(
            tenant_id = %scope.tenant_id(),
            index = kind.as_str(),
            page = request.page,
            per_page = request.per_page,
            hits = result.hits.len(),
            "completed external search"
        );
        Ok(result)
    }

    /// Reports disabled search in builds without an external engine.
    #[cfg(not(any(feature = "search-typesense", feature = "search-meilisearch")))]
    async fn engine_page(
        &self,
        _kind: IndexKind,
        _request: &SearchRequest,
        _allow_hybrid: bool,
    ) -> Result<SearchResponse, ErrorCode> {
        Err(ErrorCode::SearchDisabled)
    }
}

/// Checks the query and scope before either backend can see it.
fn validate(request: &SearchRequest, allow_hybrid: bool) -> Result<&FilterBuilder, ErrorCode> {
    let query = request.query.trim();
    if !(1..=64).contains(&query.chars().count())
        || query.contains('\0')
        || (request.hybrid_search && !allow_hybrid)
        || request.vector_query.is_some()
        || !(1..=i32::MAX as usize).contains(&request.page)
        || !(1..=i32::MAX as usize).contains(&request.per_page)
        || (request.page - 1).checked_mul(request.per_page).is_none()
    {
        return Err(ErrorCode::InvalidParams);
    }
    let scope = request.filter().ok_or(ErrorCode::InvalidParams)?;
    scope.build(SearchBackend::Typesense)?;
    Ok(scope)
}
