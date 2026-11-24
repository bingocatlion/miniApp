pub mod client;
pub mod config;
pub mod document;
pub mod error;
pub mod filter_safety;
pub mod models;
#[cfg(feature = "diesel-backend")]
pub mod projection;
pub mod schema;
pub mod traits;

#[cfg(feature = "search-meilisearch")]
pub mod meilisearch_impl;
#[cfg(feature = "search-typesense")]
pub mod typesense_impl;

pub mod embedding;
pub mod multilingual;
