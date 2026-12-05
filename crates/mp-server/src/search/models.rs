/*
 * @Description: The world is beautiful because of you, keep moving forward, young man
 * @Author: Lion
 * @version: 1.0.0
 * @Date: 2026-01-06 22:04:43
 * @LastEditors: Lion
 * @LastEditTime: 2026-01-06 22:04:43
 */
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

use super::filter_builder::FilterBuilder;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
use super::{error::SearchResult, multilingual::query::LocalizedQuery};

// Index Schema
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexSchema {
    pub name: String,
    pub fields: Vec<FieldDefinition>,
    pub default_sorting_field: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDefinition {
    pub name: String,
    pub field_type: FieldType,
    pub searchable: bool,
    pub filterable: bool,
    pub sortable: bool,
    pub optional: bool,
    pub vector_config: Option<VectorFieldConfig>,
    pub multilingual_config: Option<FieldMultilingualConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    String,
    Int32,
    Int64,
    Float,
    Bool,
    StringArray,
    Vector,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorFieldConfig {
    pub dimension: usize,
    pub metric: VectorMetric,
    pub algorithm: VectorAlgorithm,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorMetric {
    Cosine,
    DotProduct,
    Euclidean,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorAlgorithm {
    Hnsw,
    Flat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldMultilingualConfig {
    pub language: Option<String>,
    pub tokenizer: MultilingualTokenizer,
    pub min_gram: Option<usize>,
    pub max_gram: Option<usize>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultilingualTokenizer {
    Unicode,
    Icu,
    Ngram,
    Whitespace,
}

// Search Request/Response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchRequest {
    pub index_name: String,
    pub query: String,
    pub vector_query: Option<VectorQuery>,
    pub hybrid_search: bool,
    pub hybrid_alpha: Option<f32>,
    #[serde(default, deserialize_with = "reject_wire_filter")]
    pub(crate) filters: Option<FilterBuilder>,
    pub sort_by: Option<Vec<SortBy>>,
    pub page: usize,
    pub per_page: usize,
    pub highlight_fields: Option<Vec<String>>,
    pub language: Option<String>,
    /// The authoritative release lookup only consumes projection UUIDs.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    #[serde(skip)]
    pub(crate) projection_ids_only: bool,
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    #[serde(skip)]
    localized: Option<LocalizedQuery>,
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    #[serde(skip)]
    keyword_fields: Option<&'static [&'static str]>,
}

impl SearchRequest {
    /// Constructs an engine request with the default page settings.
    pub fn new(index_name: impl Into<String>, query: impl Into<String>) -> Self {
        Self {
            index_name: index_name.into(),
            query: query.into(),
            vector_query: None,
            hybrid_search: false,
            hybrid_alpha: None,
            filters: None,
            sort_by: None,
            page: 1,
            per_page: 10,
            highlight_fields: None,
            language: None,
            #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
            projection_ids_only: false,
            #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
            localized: None,
            #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
            keyword_fields: None,
        }
    }

    /// Applies the filter created from the verified request context.
    pub fn with_filter(mut self, filter: FilterBuilder) -> Self {
        self.filters = Some(filter);
        self
    }

    /// Returns the bound filter for inspection.
    pub fn filter(&self) -> Option<&FilterBuilder> {
        self.filters.as_ref()
    }

    /// Restricts a mini-app projection query to its indexed language fields.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    pub fn with_localized_fields(
        mut self,
        default_locale: &str,
        indexed_locales: &[String],
    ) -> SearchResult<Self> {
        self.localized = Some(LocalizedQuery::new(default_locale, indexed_locales)?);
        Ok(self)
    }

    /// Binds a fixed list of text fields for a console projection.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    pub(crate) fn with_keyword_fields(mut self, fields: &'static [&'static str]) -> Self {
        self.keyword_fields = Some(fields);
        self
    }

    /// Selects the backend-neutral keyword fields for the selected projection.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    pub(crate) fn search_fields(&self) -> Option<Vec<String>> {
        self.localized
            .as_ref()
            .map(|locales| locales.fields(&self.query, self.language.as_deref()))
            .or_else(|| {
                self.keyword_fields
                    .map(|fields| fields.iter().map(|field| (*field).to_owned()).collect())
            })
    }

    /// Applies the same tenant and optional conditions to both hybrid branches.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    pub(crate) fn scoped_hybrid(&self) -> SearchResult<Self> {
        let mut request = self.clone();
        if let Some(vector) = &mut request.vector_query {
            let scope = match (request.filters.take(), vector.filter.take()) {
                (Some(keyword), Some(vector)) => Some(keyword.intersect(vector)?),
                (keyword, vector) => keyword.or(vector),
            };
            vector.filter.clone_from(&scope);
            request.filters = scope;
        }
        Ok(request)
    }

    /// Checks the native semantic blend weight shared by both adapters.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    pub(crate) fn hybrid_weight(&self) -> SearchResult<f32> {
        let weight = self.hybrid_alpha.unwrap_or(0.3);
        if (0.0..=1.0).contains(&weight) {
            return Ok(weight);
        }
        Err(super::error::SearchError::InvalidSchemaError(
            "hybrid semantic weight must be between zero and one".into(),
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorQuery {
    pub field_name: String,
    pub vector: Vec<f32>,
    pub k: usize,
    #[serde(default, deserialize_with = "reject_wire_filter")]
    pub(crate) filter: Option<FilterBuilder>,
    pub threshold: Option<f32>,
}

impl VectorQuery {
    /// Constructs a vector query with an optional threshold set by its caller.
    pub fn new(field_name: impl Into<String>, vector: Vec<f32>, k: usize) -> Self {
        Self {
            field_name: field_name.into(),
            vector,
            k,
            filter: None,
            threshold: None,
        }
    }

    /// Applies the context-bound filter to the vector query.
    pub fn with_filter(mut self, filter: FilterBuilder) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Returns the bound vector filter for inspection.
    pub fn filter(&self) -> Option<&FilterBuilder> {
        self.filter.as_ref()
    }
}

/// Rejects any supplied wire filter to require a verified in-process tenant binding.
fn reject_wire_filter<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<FilterBuilder>, D::Error> {
    if Option::<serde::de::IgnoredAny>::deserialize(deserializer)?.is_some() {
        return Err(serde::de::Error::custom(
            "search filters must be bound to a verified tenant",
        ));
    }
    Ok(None)
}

#[cfg(all(
    test,
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
mod filter_tests {
    use super::*;
    use crate::search::{config::SearchBackend, filter_builder::AllowedField};
    use uuid::Uuid;

    /// A vector-only scope also protects the keyword branch of a hybrid request.
    #[test]
    fn hybrid_shares_verified_scope_between_branches() {
        let tenant = Uuid::from_u128(1);
        let scope = FilterBuilder::new(tenant)
            .and_eq(AllowedField::State, "active")
            .unwrap();
        let mut request = SearchRequest::new("fixture", "shared");
        request.vector_query = Some(VectorQuery::new("embedding", vec![0.1], 1).with_filter(scope));
        let request = request.scoped_hybrid().unwrap();
        let expected = format!("tenant_id:={tenant} && state:=active");
        assert_eq!(
            request
                .filter()
                .unwrap()
                .build(SearchBackend::Typesense)
                .unwrap(),
            expected
        );
        let vector = request.vector_query.as_ref().unwrap();
        assert_eq!(
            vector
                .filter()
                .unwrap()
                .build(SearchBackend::Typesense)
                .unwrap(),
            expected
        );

        let filter = FilterBuilder::new(tenant)
            .and_eq(AllowedField::Category, "tools")
            .unwrap();
        let combined = request.with_filter(filter).scoped_hybrid().unwrap();
        let native = combined
            .filter()
            .unwrap()
            .build(SearchBackend::Typesense)
            .unwrap();
        assert_eq!(
            native,
            format!("tenant_id:={tenant} && category:=tools && state:=active")
        );
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SortBy {
    pub field: String,
    pub direction: SortDirection,
}

impl SortBy {
    /// Formats a single field and direction for the native search APIs.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    pub(crate) fn native(&self) -> SearchResult<String> {
        if self.field.is_empty()
            || !self
                .field
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(super::error::SearchError::InvalidFilter);
        }
        let direction = match self.direction {
            SortDirection::Asc => "asc",
            SortDirection::Desc => "desc",
        };
        Ok(format!("{}:{direction}", self.field))
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub hits: Vec<Value>,
    pub total_hits: usize,
    pub page: usize,
    pub per_page: usize,
    pub took_ms: u64,
    pub highlights: Option<HashMap<String, Vec<String>>>,
    pub vector_scores: Option<HashMap<String, f32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexInfo {
    pub name: String,
    pub field_count: usize,
    pub document_count: usize,
    pub vector_field_count: usize,
    pub created_at: Option<DateTime<Utc>>,
    pub languages_supported: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct HealthStatus {
    pub healthy: bool,
    pub message: Option<String>,
    pub latency_ms: Option<u64>,
    pub version: Option<String>,
}
