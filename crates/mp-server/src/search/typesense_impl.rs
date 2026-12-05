use crate::search::config::{SearchBackend, TypesenseConfig};
use crate::search::error::{SearchError, SearchResult};
use crate::search::filter_builder::render_filter;
use crate::search::models::*;
use crate::search::traits::SearchEngineAdapter;
use async_trait::async_trait;
use serde_json::Value;
use std::time::Duration;

#[cfg(feature = "search-typesense")]
use std::sync::Arc;
#[cfg(feature = "search-typesense")]
use typesense_rs::{
    apis::{
        collections_api::{
            CollectionsApi, CollectionsApiClient, CreateCollectionParams, DeleteCollectionParams,
            GetAliasParams, GetCollectionParams, UpsertAliasParams,
        },
        configuration::{ApiKey as TsApiKey, Configuration},
        documents_api::{
            DeleteDocumentParams, DocumentsApi, DocumentsApiClient, GetDocumentParams,
            ImportDocumentsParams, IndexDocumentParams, SearchCollectionParams,
        },
        health_api::{HealthApi, HealthApiClient},
        Error as TypesenseError,
    },
    models::{CollectionAliasSchema, CollectionSchema, Field as TsField, IndexAction},
};

pub struct TypesenseAdapter {
    #[allow(dead_code)]
    config: TypesenseConfig,
    #[cfg(feature = "search-typesense")]
    client: Arc<Configuration>,
}

impl TypesenseAdapter {
    #[cfg(feature = "search-typesense")]
    pub fn new(config: TypesenseConfig) -> SearchResult<Self> {
        let client = Configuration {
            base_path: config.nodes[0].clone(),
            api_key: Some(TsApiKey {
                prefix: None,
                key: config.api_key.clone(),
            }),
            ..Configuration::default()
        };
        Ok(Self {
            config,
            client: Arc::new(client),
        })
    }

    #[cfg(not(feature = "search-typesense"))]
    pub fn new(config: TypesenseConfig) -> SearchResult<Self> {
        Ok(Self { config })
    }

    #[cfg(feature = "search-typesense")]
    fn map_field_type(ft: FieldType) -> String {
        match ft {
            FieldType::String => "string".to_string(),
            FieldType::Int32 => "int32".to_string(),
            FieldType::Int64 => "int64".to_string(),
            FieldType::Float => "float".to_string(),
            FieldType::Bool => "bool".to_string(),
            FieldType::StringArray => "string[]".to_string(),
            FieldType::Vector => "float[]".to_string(),
        }
    }
}

fn ensure_typesense_identifier(value: &str) -> SearchResult<()> {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return Err(SearchError::InvalidSchemaError(
            "Typesense vector field name must not be empty".to_string(),
        ));
    };

    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(SearchError::InvalidSchemaError(
            "Typesense vector field name must start with a letter or underscore".to_string(),
        ));
    }

    if !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.') {
        return Err(SearchError::InvalidSchemaError(
            "Typesense vector field name contains unsupported characters".to_string(),
        ));
    }

    Ok(())
}

/// Preserves API status without putting engine responses or connection details into logs.
fn map_engine_error<T>(error: TypesenseError<T>) -> SearchError {
    match error {
        TypesenseError::ResponseError(response)
            if matches!(response.status.as_u16(), 401 | 403) =>
        {
            SearchError::AuthenticationError("Typesense rejected the search API key".into())
        }
        TypesenseError::ResponseError(response) => SearchError::EngineApiError {
            code: response.status.as_u16(),
            message: "Typesense request failed".into(),
        },
        TypesenseError::Reqwest(_) | TypesenseError::Io(_) => {
            SearchError::ConnectionError("Typesense endpoint unavailable".into())
        }
        TypesenseError::Serde(_) => {
            SearchError::SerializationError("invalid Typesense response".into())
        }
    }
}

/// Reads one import receipt. Typesense reports per-document failures in HTTP 200 bodies.
fn parse_import_result(line: &str) -> SearchResult<String> {
    #[derive(serde::Deserialize)]
    struct Receipt {
        success: bool,
        id: Option<String>,
        code: Option<u16>,
    }

    let receipt: Receipt = serde_json::from_str(line)
        .map_err(|_| SearchError::SerializationError("invalid Typesense import receipt".into()))?;
    if !receipt.success {
        return Err(SearchError::EngineApiError {
            code: receipt.code.unwrap_or(400),
            message: "Typesense rejected a document in the import batch".into(),
        });
    }
    receipt
        .id
        .ok_or_else(|| SearchError::SerializationError("Typesense import receipt has no id".into()))
}

fn build_typesense_vector_query(query: &VectorQuery) -> SearchResult<String> {
    ensure_typesense_identifier(&query.field_name)?;

    if query.vector.is_empty() {
        return Err(SearchError::InvalidSchemaError(
            "Typesense vector query must include at least one vector value".to_string(),
        ));
    }

    if query.k == 0 {
        return Err(SearchError::InvalidSchemaError(
            "Typesense vector query k must be greater than zero".to_string(),
        ));
    }
    if query.k > u32::MAX as usize {
        return Err(SearchError::InvalidSchemaError(
            "Typesense vector query k exceeds supported range".to_string(),
        ));
    }

    if query.vector.iter().any(|value| !value.is_finite()) {
        return Err(SearchError::InvalidSchemaError(
            "Typesense vector query values must be finite".to_string(),
        ));
    }

    let vec_str = format!(
        "[{}]",
        query
            .vector
            .iter()
            .map(|v| {
                if v.abs() >= 1e-6 && v.abs() < 1e6 {
                    format!("{:.6}", v)
                } else {
                    format!("{:e}", v)
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    );

    // Typesense syntax (v0.25+ / 27.x): `field:([v1,...,vN], k:K[, distance_threshold:T])`. The upstream
    // `field:[...]:k=K` form is rejected by the server ("Malformed vector query string").
    let mut params = format!("k:{}", query.k as u32);
    if let Some(threshold) = query.threshold {
        if threshold.is_finite() && (0.0..=1.0).contains(&threshold) {
            params = format!("{params}, distance_threshold:{threshold}");
        }
    }
    Ok(format!("{}:({}, {})", query.field_name, vec_str, params))
}

/// `filter_by` of a vector search (Typesense applies it to the nearest-neighbour candidates).
fn build_typesense_vector_filter(query: &VectorQuery) -> SearchResult<Option<String>> {
    render_filter(query.filter.as_ref(), SearchBackend::Typesense)
}

#[async_trait]
impl SearchEngineAdapter for TypesenseAdapter {
    async fn connect(&self) -> SearchResult<()> {
        self.check_health().await.map(|_| ())
    }

    #[cfg(feature = "search-typesense")]
    async fn check_health(&self) -> SearchResult<HealthStatus> {
        let api = HealthApiClient::new(self.client.clone());
        match api.health().await {
            Ok(health) => Ok(HealthStatus {
                healthy: health.ok,
                message: Some("Typesense is healthy".to_string()),
                latency_ms: None,
                version: None,
            }),
            Err(e) => Err(SearchError::ConnectionError(format!("{:?}", e))),
        }
    }

    #[cfg(not(feature = "search-typesense"))]
    async fn check_health(&self) -> SearchResult<HealthStatus> {
        Ok(HealthStatus {
            healthy: false,
            message: Some("Feature disabled".into()),
            latency_ms: None,
            version: None,
        })
    }

    #[cfg(feature = "search-typesense")]
    /// Creates a collection with the declared search, facet, sort and locale settings.
    async fn create_index(&self, schema: &IndexSchema) -> SearchResult<()> {
        let fields: Vec<TsField> = schema
            .fields
            .iter()
            .map(|field| {
                let sortable =
                    field.sortable || schema.default_sorting_field.as_ref() == Some(&field.name);
                TsField {
                    name: field.name.clone(),
                    r#type: Self::map_field_type(field.field_type),
                    optional: Some(field.optional),
                    facet: Some(field.filterable),
                    index: Some(
                        field.searchable
                            || field.filterable
                            || sortable
                            || field.vector_config.is_some(),
                    ),
                    sort: Some(sortable),
                    locale: field
                        .multilingual_config
                        .as_ref()
                        .and_then(|config| config.language.clone()),
                    num_dim: field
                        .vector_config
                        .as_ref()
                        .map(|config| config.dimension as i32),
                    ..TsField::default()
                }
            })
            .collect();

        let collection_schema = CollectionSchema {
            name: schema.name.clone(),
            fields,
            default_sorting_field: schema.default_sorting_field.clone(),
            enable_nested_fields: None,
            symbols_to_index: None,
            token_separators: None,
            voice_query_model: None,
        };

        let api = CollectionsApiClient::new(self.client.clone());
        let params = CreateCollectionParams { collection_schema };

        tracing::debug!(index = %schema.name, fields = schema.fields.len(), "create Typesense collection");
        let result = api
            .create_collection(params)
            .await
            .map_err(|error| match error {
                TypesenseError::ResponseError(response) if response.status.as_u16() == 409 => {
                    SearchError::IndexAlreadyExistsError(schema.name.clone())
                }
                other => map_engine_error(other),
            });
        tracing::debug!(index = %schema.name, created = result.is_ok(), "Typesense collection creation finished");
        result.map(|_| ())
    }

    #[cfg(not(feature = "search-typesense"))]
    async fn create_index(&self, _schema: &IndexSchema) -> SearchResult<()> {
        Err(SearchError::UnsupportedFeature {
            feature: "create_index".into(),
            engine: "typesense".into(),
        })
    }

    #[cfg(feature = "search-typesense")]
    async fn update_index(&self, _schema: &IndexSchema) -> SearchResult<()> {
        Err(SearchError::UnsupportedFeature {
            feature: "update_index".into(),
            engine: "typesense".into(),
        })
    }

    #[cfg(not(feature = "search-typesense"))]
    async fn update_index(&self, _schema: &IndexSchema) -> SearchResult<()> {
        Err(SearchError::UnsupportedFeature {
            feature: "update_index".into(),
            engine: "typesense".into(),
        })
    }

    #[cfg(feature = "search-typesense")]
    async fn delete_index(&self, name: &str) -> SearchResult<()> {
        let api = CollectionsApiClient::new(self.client.clone());
        let params = DeleteCollectionParams {
            collection_name: name.to_string(),
        };
        match api.delete_collection(params).await {
            Ok(_) => Ok(()),
            Err(TypesenseError::ResponseError(response)) if response.status.as_u16() == 404 => {
                Err(SearchError::IndexNotFoundError(name.into()))
            }
            Err(error) => Err(map_engine_error(error)),
        }
    }

    #[cfg(not(feature = "search-typesense"))]
    async fn delete_index(&self, _name: &str) -> SearchResult<()> {
        Err(SearchError::UnsupportedFeature {
            feature: "delete_index".into(),
            engine: "typesense".into(),
        })
    }

    async fn get_index_info(&self, _name: &str) -> SearchResult<IndexInfo> {
        Err(SearchError::UnsupportedFeature {
            feature: "get_index_info".into(),
            engine: "typesense".into(),
        })
    }

    async fn list_indexes(&self) -> SearchResult<Vec<IndexInfo>> {
        Err(SearchError::UnsupportedFeature {
            feature: "list_indexes".into(),
            engine: "typesense".into(),
        })
    }

    /// Atomically repoints a native collection alias to an existing physical collection.
    async fn swap_alias(&self, alias: &str, target: &str) -> SearchResult<()> {
        let api = CollectionsApiClient::new(self.client.clone());
        let collection = api
            .get_collection(GetCollectionParams {
                collection_name: target.into(),
            })
            .await;
        match collection {
            Ok(collection) if collection.name == target => {}
            Ok(_) => return Err(SearchError::IndexNotFoundError(target.into())),
            Err(TypesenseError::ResponseError(response)) if response.status.as_u16() == 404 => {
                return Err(SearchError::IndexNotFoundError(target.into()));
            }
            Err(error) => return Err(map_engine_error(error)),
        }
        api.upsert_alias(UpsertAliasParams {
            alias_name: alias.into(),
            collection_alias_schema: Some(CollectionAliasSchema::new(target.into())),
        })
        .await
        .map_err(map_engine_error)?;
        tracing::debug!(engine = "typesense", "search alias target published");
        Ok(())
    }

    /// Reads the physical name stored in a native Typesense alias.
    async fn get_alias(&self, alias: &str) -> SearchResult<Option<String>> {
        let api = CollectionsApiClient::new(self.client.clone());
        let target = match api
            .get_alias(GetAliasParams {
                alias_name: alias.into(),
            })
            .await
        {
            Ok(alias) => Some(alias.collection_name),
            Err(TypesenseError::ResponseError(response)) if response.status.as_u16() == 404 => None,
            Err(error) => return Err(map_engine_error(error)),
        };
        tracing::debug!(
            engine = "typesense",
            found = target.is_some(),
            "search alias target read"
        );
        Ok(target)
    }

    #[cfg(feature = "search-typesense")]
    async fn add_document(&self, index: &str, doc: Value) -> SearchResult<String> {
        let api = DocumentsApiClient::new(self.client.clone());
        let params = IndexDocumentParams {
            collection_name: index.to_string(),
            body: doc,
            action: None,
            dirty_values: None,
        };

        match api.index_document(params).await {
            Ok(response) => {
                if let Some(id) = response.get("id").and_then(|v| v.as_str()) {
                    Ok(id.to_string())
                } else {
                    Ok("unknown".to_string())
                }
            }
            Err(e) => Err(SearchError::EngineApiError {
                code: 500,
                message: format!("{:?}", e),
            }),
        }
    }

    #[cfg(not(feature = "search-typesense"))]
    async fn add_document(&self, _index: &str, _doc: Value) -> SearchResult<String> {
        Err(SearchError::UnsupportedFeature {
            feature: "add_document".into(),
            engine: "typesense".into(),
        })
    }

    /// Upserts a batch and checks each import result before acknowledging it to the caller.
    async fn add_documents(&self, index: &str, docs: Vec<Value>) -> SearchResult<Vec<String>> {
        if docs.is_empty() {
            return Ok(Vec::new());
        }
        let count = docs.len();
        let body = docs
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let response = DocumentsApiClient::new(self.client.clone())
            .import_documents(ImportDocumentsParams {
                collection_name: index.into(),
                body,
                batch_size: None,
                return_id: Some(true),
                remote_embedding_batch_size: None,
                return_doc: None,
                action: Some(IndexAction::Upsert),
                dirty_values: None,
            })
            .await
            .map_err(map_engine_error)?;
        if response.lines().count() != count {
            return Err(SearchError::SerializationError(
                "Typesense import returned an unexpected result count".into(),
            ));
        }
        let ids = response
            .lines()
            .map(parse_import_result)
            .collect::<SearchResult<Vec<_>>>()?;
        tracing::debug!(
            engine = "typesense",
            count,
            "search document batch committed"
        );
        Ok(ids)
    }

    async fn update_document(&self, _index: &str, _id: &str, _doc: Value) -> SearchResult<()> {
        #[cfg(feature = "search-typesense")]
        {
            let api = DocumentsApiClient::new(self.client.clone());
            let params = IndexDocumentParams {
                collection_name: _index.to_string(),
                body: _doc,
                action: Some("update".to_string()),
                dirty_values: None,
            };
            match api.index_document(params).await {
                Ok(_) => Ok(()),
                Err(e) => Err(SearchError::EngineApiError {
                    code: 500,
                    message: format!("{:?}", e),
                }),
            }
        }
        #[cfg(not(feature = "search-typesense"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "update_document".into(),
                engine: "typesense".into(),
            })
        }
    }

    async fn delete_document(&self, index: &str, id: &str) -> SearchResult<()> {
        #[cfg(feature = "search-typesense")]
        {
            let api = DocumentsApiClient::new(self.client.clone());
            let params = DeleteDocumentParams {
                collection_name: index.to_string(),
                document_id: id.to_string(),
            };
            match api.delete_document(params).await {
                Ok(_) => Ok(()),
                Err(TypesenseError::ResponseError(response)) if response.status.as_u16() == 404 => {
                    Err(SearchError::DocumentNotFoundError {
                        index: index.into(),
                        id: id.into(),
                    })
                }
                Err(error) => Err(map_engine_error(error)),
            }
        }
        #[cfg(not(feature = "search-typesense"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "delete_document".into(),
                engine: "typesense".into(),
            })
        }
    }

    async fn delete_documents(&self, _index: &str, _ids: Vec<String>) -> SearchResult<()> {
        #[cfg(feature = "search-typesense")]
        {
            use futures_util::{stream, StreamExt, TryStreamExt};

            stream::iter(_ids)
                .map(|id| async move {
                    match self.delete_document(_index, &id).await {
                        Err(SearchError::DocumentNotFoundError { .. }) => Ok(()),
                        result => result,
                    }
                })
                .buffer_unordered(16)
                .try_for_each(|()| async { Ok(()) })
                .await
        }
        #[cfg(not(feature = "search-typesense"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "delete_documents".into(),
                engine: "typesense".into(),
            })
        }
    }

    #[cfg(feature = "search-typesense")]
    async fn get_document(&self, index: &str, id: &str) -> SearchResult<Value> {
        let api = DocumentsApiClient::new(self.client.clone());
        let params = GetDocumentParams {
            collection_name: index.to_string(),
            document_id: id.to_string(),
        };
        match api.get_document(params).await {
            Ok(doc) => Ok(doc),
            Err(TypesenseError::ResponseError(response)) if response.status.as_u16() == 404 => {
                Err(SearchError::DocumentNotFoundError {
                    index: index.to_string(),
                    id: id.to_string(),
                })
            }
            Err(error) => Err(map_engine_error(error)),
        }
    }

    #[cfg(not(feature = "search-typesense"))]
    async fn get_document(&self, _index: &str, _id: &str) -> SearchResult<Value> {
        Err(SearchError::UnsupportedFeature {
            feature: "get_document".into(),
            engine: "typesense".into(),
        })
    }

    async fn clear_index(&self, _index: &str) -> SearchResult<()> {
        #[cfg(feature = "search-typesense")]
        {
            let api = CollectionsApiClient::new(self.client.clone());
            let params = DeleteCollectionParams {
                collection_name: _index.to_string(),
            };
            match api.delete_collection(params).await {
                Ok(_) => Ok(()),
                Err(e) => Err(SearchError::EngineApiError {
                    code: 500,
                    message: format!("{:?}", e),
                }),
            }
        }
        #[cfg(not(feature = "search-typesense"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "clear_index".into(),
                engine: "typesense".into(),
            })
        }
    }

    #[cfg(feature = "search-typesense")]
    async fn search(&self, request: &SearchRequest) -> SearchResult<SearchResponse> {
        let api = DocumentsApiClient::new(self.client.clone());
        let filter_by = render_filter(request.filters.as_ref(), SearchBackend::Typesense)?;
        let query_by = request
            .search_fields()
            .map_or_else(|| "*".into(), |fields| fields.join(","));
        let sort_by = request
            .sort_by
            .as_deref()
            .filter(|sort| !sort.is_empty())
            .map(|sort| {
                sort.iter()
                    .map(SortBy::native)
                    .collect::<SearchResult<Vec<_>>>()
            })
            .transpose()?
            .map(|sort| sort.join(","));

        let params = SearchCollectionParams {
            collection_name: request.index_name.clone(),
            q: request.query.clone(),
            query_by,
            filter_by,
            query_by_weights: None,
            text_match_type: None,
            prefix: None,
            infix: None,
            max_extra_prefix: None,
            max_extra_suffix: None,
            sort_by,
            facet_by: None,
            max_facet_values: None,
            facet_query: None,
            num_typos: None,
            page: Some(request.page as i32),
            per_page: Some(request.per_page as i32),
            limit: None,
            offset: None,
            group_by: None,
            group_limit: None,
            group_missing_values: None,
            include_fields: None,
            exclude_fields: None,
            highlight_full_fields: None,
            highlight_affix_num_tokens: None,
            highlight_start_tag: None,
            highlight_end_tag: None,
            enable_highlight_v1: None,
            snippet_threshold: None,
            drop_tokens_threshold: None,
            drop_tokens_mode: None,
            typo_tokens_threshold: None,
            enable_typos_for_alpha_numerical_tokens: None,
            filter_curated_hits: None,
            enable_synonyms: None,
            synonym_prefix: None,
            synonym_num_typos: None,
            pinned_hits: None,
            hidden_hits: None,
            override_tags: None,
            highlight_fields: None,
            pre_segmented_query: None,
            preset: None,
            enable_overrides: None,
            prioritize_exact_match: None,
            prioritize_token_position: None,
            prioritize_num_matching_fields: None,
            enable_typos_for_numerical_tokens: None,
            exhaustive_search: None,
            search_cutoff_ms: None,
            use_cache: None,
            cache_ttl: None,
            min_len_1typo: None,
            min_len_2typo: None,
            vector_query: None,
            remote_embedding_timeout_ms: None,
            remote_embedding_num_tries: None,
            facet_strategy: None,
            stopwords: None,
            facet_return_parent: None,
            voice_query: None,
            conversation: None,
            conversation_model_id: None,
            conversation_id: None,
            max_candidates: None,    // Added field
            split_join_tokens: None, // Added field
        };

        // Wrap search_collection call with timeout to prevent indefinite hangs
        match tokio::time::timeout(Duration::from_secs(10), api.search_collection(params)).await {
            Ok(Ok(res)) => {
                let hits = res
                    .hits
                    .unwrap_or_default()
                    .into_iter()
                    .map(|h| {
                        h.document
                            .map(|d| serde_json::to_value(d).unwrap_or(Value::Null))
                            .unwrap_or(Value::Null)
                    })
                    .collect();
                Ok(SearchResponse {
                    hits,
                    total_hits: res.found.unwrap_or(0) as usize,
                    page: res.page.unwrap_or(1) as usize,
                    per_page: request.per_page,
                    took_ms: res.search_time_ms.unwrap_or(0) as u64,
                    highlights: None,
                    vector_scores: None,
                })
            }
            Ok(Err(error)) => Err(map_engine_error(error)),
            Err(_) => Err(SearchError::TimeoutError { timeout_ms: 10_000 }),
        }
    }

    #[cfg(not(feature = "search-typesense"))]
    async fn search(&self, _request: &SearchRequest) -> SearchResult<SearchResponse> {
        Err(SearchError::UnsupportedFeature {
            feature: "search".into(),
            engine: "typesense".into(),
        })
    }

    async fn vector_search(
        &self,
        _index: &str,
        _query: &VectorQuery,
    ) -> SearchResult<SearchResponse> {
        #[cfg(feature = "search-typesense")]
        {
            // Typesense vector_query: `field:([v1,...,vN], k:K[, distance_threshold:T])`; filter via filter_by.
            let vq = build_typesense_vector_query(_query)?;
            let filter_by = build_typesense_vector_filter(_query)?;

            let api = DocumentsApiClient::new(self.client.clone());
            let params = SearchCollectionParams {
                collection_name: _index.to_string(),
                q: "*".to_string(),
                query_by: String::from("*"),
                filter_by,
                query_by_weights: None,
                text_match_type: None,
                prefix: None,
                infix: None,
                max_extra_prefix: None,
                max_extra_suffix: None,
                sort_by: None,
                facet_by: None,
                max_facet_values: None,
                facet_query: None,
                num_typos: None,
                page: Some(1),
                per_page: Some(_query.k as i32),
                limit: None,
                offset: None,
                group_by: None,
                group_limit: None,
                group_missing_values: None,
                include_fields: None,
                exclude_fields: None,
                highlight_full_fields: None,
                highlight_affix_num_tokens: None,
                highlight_start_tag: None,
                highlight_end_tag: None,
                enable_highlight_v1: None,
                snippet_threshold: None,
                drop_tokens_threshold: None,
                drop_tokens_mode: None,
                typo_tokens_threshold: None,
                enable_typos_for_alpha_numerical_tokens: None,
                filter_curated_hits: None,
                enable_synonyms: None,
                synonym_prefix: None,
                synonym_num_typos: None,
                pinned_hits: None,
                hidden_hits: None,
                override_tags: None,
                highlight_fields: None,
                pre_segmented_query: None,
                preset: None,
                enable_overrides: None,
                prioritize_exact_match: None,
                prioritize_token_position: None,
                prioritize_num_matching_fields: None,
                enable_typos_for_numerical_tokens: None,
                exhaustive_search: None,
                search_cutoff_ms: None,
                use_cache: None,
                cache_ttl: None,
                min_len_1typo: None,
                min_len_2typo: None,
                vector_query: Some(vq),
                remote_embedding_timeout_ms: None,
                remote_embedding_num_tries: None,
                facet_strategy: None,
                stopwords: None,
                facet_return_parent: None,
                voice_query: None,
                conversation: None,
                conversation_model_id: None,
                conversation_id: None,
                max_candidates: None,
                split_join_tokens: None,
            };

            match tokio::time::timeout(Duration::from_secs(10), api.search_collection(params)).await
            {
                Ok(Ok(res)) => {
                    let mut hits_vals = Vec::new();
                    let mut vec_scores = std::collections::HashMap::new();
                    if let Some(hs) = res.hits {
                        for h in hs.into_iter() {
                            if let Some(doc) = h.document {
                                hits_vals.push(serde_json::to_value(&doc).unwrap_or(Value::Null));
                                if let Some(dist) = h.vector_distance {
                                    if let Some(id) = doc.get("id").and_then(|v| v.as_str()) {
                                        vec_scores.insert(id.to_string(), dist);
                                    }
                                }
                            } else {
                                hits_vals.push(Value::Null);
                            }
                        }
                    }
                    Ok(SearchResponse {
                        hits: hits_vals,
                        total_hits: res.found.unwrap_or(0) as usize,
                        page: res.page.unwrap_or(1) as usize,
                        per_page: _query.k,
                        took_ms: res.search_time_ms.unwrap_or(0) as u64,
                        highlights: None,
                        vector_scores: if vec_scores.is_empty() {
                            None
                        } else {
                            Some(vec_scores)
                        },
                    })
                }
                Ok(Err(e)) => Err(SearchError::EngineApiError {
                    code: 500,
                    message: format!("{:?}", e),
                }),
                Err(_) => Err(SearchError::EngineApiError {
                    code: 500,
                    message: "Vector search request timed out after 10 seconds".to_string(),
                }),
            }
        }
        #[cfg(not(feature = "search-typesense"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "vector_search".into(),
                engine: "typesense".into(),
            })
        }
    }

    async fn hybrid_search(&self, _request: &SearchRequest) -> SearchResult<SearchResponse> {
        #[cfg(feature = "search-typesense")]
        {
            let request = _request.scoped_hybrid()?;
            render_filter(request.filters.as_ref(), SearchBackend::Typesense)?;
            // Basic hybrid: merge keyword and vector results, giving priority to vector results
            let mut combined: Vec<Value> = Vec::new();
            let mut seen = std::collections::HashSet::new();

            // Only do keyword search if query is not empty
            let kw = if !request.query.is_empty() {
                self.search(&request).await.ok()
            } else {
                None
            };

            let vs = if let Some(vq) = &request.vector_query {
                self.vector_search(&request.index_name, vq).await.ok()
            } else {
                None
            };

            // Add vector results first (higher priority)
            if let Some(vres) = vs {
                for h in vres.hits.into_iter() {
                    if let Some(id) = h.get("id").and_then(|v| v.as_str()) {
                        seen.insert(id.to_string());
                    }
                    combined.push(h);
                }
            }

            // Add keyword results (excluding already-seen docs)
            if let Some(kres) = kw {
                for h in kres.hits.into_iter() {
                    if let Some(id) = h.get("id").and_then(|v| v.as_str()) {
                        if !seen.contains(id) {
                            combined.push(h);
                        }
                    } else {
                        combined.push(h);
                    }
                }
            }

            let per_page = combined.len();
            Ok(SearchResponse {
                hits: combined,
                total_hits: 0,
                page: 1,
                per_page,
                took_ms: 0,
                highlights: None,
                vector_scores: None,
            })
        }
        #[cfg(not(feature = "search-typesense"))]
        {
            Err(SearchError::UnsupportedFeature {
                feature: "hybrid_search".into(),
                engine: "typesense".into(),
            })
        }
    }

    fn backend_name(&self) -> &'static str {
        "typesense"
    }
    fn supports_vector_search(&self) -> bool {
        true
    }
    fn supports_hybrid_search(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{build_typesense_vector_filter, build_typesense_vector_query};
    use crate::search::filter_builder::{AllowedField, FilterBuilder};
    use crate::search::models::VectorQuery;
    use uuid::Uuid;

    /// Supplies the vector parameters shared by syntax tests.
    fn query(field_name: &str) -> VectorQuery {
        let mut query = VectorQuery::new(field_name, vec![0.25, -0.5, 0.00000001], 3);
        query.threshold = Some(0.8);
        query
    }

    #[test]
    fn typesense_vector_query_accepts_safe_field_and_filter() {
        let filter = FilterBuilder::new(Uuid::from_u128(1))
            .and_eq(AllowedField::Category, "electronics")
            .unwrap();
        let query = query("embedding.v1").with_filter(filter);
        let built = build_typesense_vector_query(&query).expect("safe query should build");

        assert_eq!(
            built,
            "embedding.v1:([0.250000,-0.500000,1e-8], k:3, distance_threshold:0.8)"
        );
        assert_eq!(
            build_typesense_vector_filter(&query).expect("safe filter"),
            Some("tenant_id:=00000000-0000-0000-0000-000000000001 && category:=electronics".into())
        );
    }

    #[test]
    fn typesense_vector_query_rejects_field_syntax_injection() {
        let err = build_typesense_vector_query(&query("embedding:k=100"))
            .expect_err("field syntax injection must be rejected");

        assert!(err
            .to_string()
            .contains("Typesense vector field name contains unsupported characters"));
    }

    #[test]
    fn typesense_vector_query_rejects_filter_clause_injection() {
        let mut encoded = serde_json::to_value(query("embedding")).unwrap();
        encoded["filter"] = serde_json::json!("category:=electronics:filter=tenant_id:=other");
        let err = serde_json::from_value::<VectorQuery>(encoded)
            .expect_err("filter clause injection must be rejected");
        assert!(err.to_string().contains("verified tenant"));
    }

    #[test]
    fn typesense_vector_query_rejects_non_finite_values() {
        let mut vector_query = query("embedding");
        vector_query.vector = vec![0.1, f32::NAN];

        let err = build_typesense_vector_query(&vector_query)
            .expect_err("non-finite vector values must be rejected");

        assert!(err
            .to_string()
            .contains("Typesense vector query values must be finite"));
    }

    #[test]
    fn typesense_vector_query_rejects_zero_k() {
        let mut vector_query = query("embedding");
        vector_query.k = 0;

        let err = build_typesense_vector_query(&vector_query)
            .expect_err("zero result limit must be rejected");

        assert!(err
            .to_string()
            .contains("Typesense vector query k must be greater than zero"));
    }

    #[test]
    fn typesense_vector_query_rejects_truncating_k() {
        let mut vector_query = query("embedding");
        vector_query.k = u32::MAX as usize + 1;

        let err = build_typesense_vector_query(&vector_query)
            .expect_err("oversized result limit must be rejected");

        assert!(err
            .to_string()
            .contains("Typesense vector query k exceeds supported range"));
    }
}
