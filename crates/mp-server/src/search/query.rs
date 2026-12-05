//! Keyword search for mini-app console and distribution callers.

use crate::{db::DbPool, errors::ErrorCode};

use super::{
    config::SearchBackend,
    fallback,
    filter_builder::FilterBuilder,
    metrics,
    models::{SearchRequest, SearchResponse},
};
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
use {super::client::SearchClient, crate::search_index::IndexKind, std::sync::Arc};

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
        let (result, fallback) = match self.engine_page(request).await {
            Err(ErrorCode::SearchDisabled | ErrorCode::SearchUnavailable) => {
                let scope = validate(request)?;
                let result = fallback::keyword(
                    pool,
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
        let result = self.engine_page(request).await;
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
    async fn engine_page(&self, request: &SearchRequest) -> Result<SearchResponse, ErrorCode> {
        let (prefix, client) = self.engine.as_ref().ok_or(ErrorCode::SearchDisabled)?;
        let scope = validate(request)?;
        let mut request = request.clone();
        request.index_name = IndexKind::MiniApps.alias(prefix, scope.tenant_id());
        request.query = request.query.trim().to_owned();
        let result = client.search(&request).await;
        tracing::debug!(
            tenant_id = %scope.tenant_id(),
            page = request.page,
            per_page = request.per_page,
            hits = result.as_ref().ok().map(|page| page.hits.len()),
            "completed external mini-app search"
        );
        result.map_err(|error| ErrorCode::from(&error))
    }

    /// Reports disabled search in builds without an external engine.
    #[cfg(not(any(feature = "search-typesense", feature = "search-meilisearch")))]
    async fn engine_page(&self, _request: &SearchRequest) -> Result<SearchResponse, ErrorCode> {
        Err(ErrorCode::SearchDisabled)
    }
}

/// Enforces the keyword contract and checks the typed scope before either backend can see it.
fn validate(request: &SearchRequest) -> Result<&FilterBuilder, ErrorCode> {
    let query = request.query.trim();
    if !(1..=64).contains(&query.chars().count())
        || query.contains('\0')
        || request.hybrid_search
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
