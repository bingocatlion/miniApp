#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod client;
pub mod config;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod document;
pub mod error;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod filter_builder;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod filter_safety;
#[cfg(all(
    feature = "diesel-backend",
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
pub mod indexer;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod models;
#[cfg(all(
    feature = "diesel-backend",
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
pub mod projection;
#[cfg(all(
    feature = "diesel-backend",
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
pub mod queue;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod schema;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod traits;

#[cfg(feature = "search-meilisearch")]
pub mod meilisearch_impl;
#[cfg(feature = "search-typesense")]
pub mod typesense_impl;

#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod embedding;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod multilingual;
