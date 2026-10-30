pub mod local;
#[cfg(feature = "search-embedding-openai")]
pub mod openai;
pub mod traits;

pub use traits::EmbeddingProvider;
