#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod client;
pub mod config;
#[cfg(all(
    feature = "diesel-backend",
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
mod delivery;
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub mod document;
pub mod error;
#[cfg(feature = "diesel-backend")]
mod fallback;
pub mod filter_builder;
pub mod filter_safety;
#[cfg(all(
    feature = "diesel-backend",
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
pub mod indexer;
#[cfg(feature = "diesel-backend")]
pub(crate) mod metrics;
pub mod models;
#[cfg(all(
    feature = "diesel-backend",
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
mod plan;
#[cfg(all(
    feature = "diesel-backend",
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
pub mod projection;
#[cfg(feature = "diesel-backend")]
pub mod query;
#[cfg(all(
    feature = "diesel-backend",
    any(feature = "search-typesense", feature = "search-meilisearch")
))]
pub mod queue;
#[cfg(feature = "diesel-backend")]
pub mod rebuild;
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
