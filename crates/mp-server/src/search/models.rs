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
    pub filters: Option<String>,
    pub sort_by: Option<Vec<SortBy>>,
    pub page: usize,
    pub per_page: usize,
    pub highlight_fields: Option<Vec<String>>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorQuery {
    pub field_name: String,
    pub vector: Vec<f32>,
    pub k: usize,
    pub filter: Option<String>,
    pub threshold: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SortBy {
    pub field: String,
    pub direction: SortDirection,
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
