pub mod detector;
pub(crate) mod query;
pub mod tokenizer;

use super::error::{SearchError, SearchResult};

/// Returns the lower-case primary language used by schemas, documents and queries.
pub(crate) fn locale_language(locale: &str) -> SearchResult<String> {
    let language = locale
        .split_once('-')
        .map_or(locale, |(language, _)| language);
    if !(2..=8).contains(&language.len())
        || !language.bytes().all(|byte| byte.is_ascii_alphabetic())
    {
        return Err(SearchError::InvalidSchemaError(
            "invalid projection locale language".into(),
        ));
    }
    Ok(language.to_ascii_lowercase())
}
