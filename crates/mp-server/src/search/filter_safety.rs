use crate::search::error::{SearchError, SearchResult};

pub(crate) const MAX_FILTER_LEN: usize = 2048;

fn invalid_filter(message: &str) -> SearchError {
    SearchError::InvalidSchemaError(message.to_string())
}

fn is_safe_filter_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(
            ch,
            '_' | '.'
                | '-'
                | ' '
                | '\t'
                | ':'
                | '='
                | '!'
                | '<'
                | '>'
                | '('
                | ')'
                | '['
                | ']'
                | ','
                | '\''
                | '"'
                | '*'
        )
}

fn starts_like_identifier(value: &str) -> bool {
    value
        .chars()
        .next()
        .map(|ch| ch.is_ascii_alphabetic() || ch == '_')
        .unwrap_or(false)
}

/// Validate the portable search filter subset accepted by backend search adapters.
///
/// Typesense and Meilisearch do not expose SQL-style parameter binding for filter
/// strings, so the backend only forwards a conservative expression subset.
pub fn validate_search_filter(filter: &str) -> SearchResult<()> {
    validate_filter(filter, false)
}

/// Validates a complete builder expression, allowing its Typesense conjunction separators.
pub(crate) fn validate_generated_filter(filter: &str) -> SearchResult<()> {
    validate_filter(filter, true)
}

/// Applies the shared length, character and forbidden-fragment checks.
fn validate_filter(filter: &str, generated: bool) -> SearchResult<()> {
    let trimmed = filter.trim();
    if trimmed.is_empty() {
        return Ok(());
    }

    if trimmed.len() > MAX_FILTER_LEN {
        return Err(invalid_filter("search filter exceeds maximum length"));
    }

    if !trimmed.is_ascii() {
        return Err(invalid_filter("search filter must be ASCII"));
    }

    let allow_and = generated && trimmed.split(" && ").all(|clause| !clause.contains('&'));
    if trimmed
        .chars()
        .any(|ch| !(is_safe_filter_char(ch) || (allow_and && ch == '&')))
    {
        return Err(invalid_filter(
            "search filter contains unsupported characters",
        ));
    }

    let lower = trimmed.to_ascii_lowercase();
    let forbidden_fragments = [
        "--",
        "/*",
        "*/",
        ";",
        "$",
        "\\",
        "`",
        "javascript:",
        "function",
        "eval",
        "vector_query",
        ":filter=",
        ":k=",
        ":threshold=",
        ":alpha=",
    ];

    if forbidden_fragments
        .iter()
        .any(|fragment| lower.contains(fragment))
    {
        return Err(invalid_filter("search filter contains unsafe syntax"));
    }

    if !starts_like_identifier(trimmed) && !trimmed.starts_with('(') {
        return Err(invalid_filter(
            "search filter must start with a field name or grouped expression",
        ));
    }

    Ok(())
}

pub fn safe_search_filter(filter: &Option<String>) -> SearchResult<Option<String>> {
    match filter {
        Some(value) => {
            let trimmed = value.trim();
            validate_search_filter(trimmed)?;
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::{safe_search_filter, validate_search_filter};

    #[test]
    fn search_filter_accepts_supported_subset() {
        validate_search_filter("tenant_id = 42 AND category = 'electronics'")
            .expect("simple equality filter should be accepted");
        validate_search_filter("(price >= 100 AND price < 200) OR tags IN [sale,clearance]")
            .expect("grouped range and IN filter should be accepted");
        validate_search_filter("category:=electronics").expect("Typesense equality should work");
    }

    #[test]
    fn search_filter_trims_before_forwarding() {
        let safe = safe_search_filter(&Some("  category = 'books'  ".to_string()))
            .expect("trimmed filter should be valid");

        assert_eq!(safe.as_deref(), Some("category = 'books'"));
    }

    #[test]
    fn search_filter_rejects_statement_chaining() {
        let err = validate_search_filter("tenant_id = 42; DROP TABLE messages")
            .expect_err("statement chaining must be rejected");

        let message = err.to_string();
        assert!(message.contains("unsafe syntax") || message.contains("unsupported characters"));
    }

    #[test]
    fn search_filter_rejects_vector_query_clause_injection() {
        let err = validate_search_filter("category:=electronics:filter=tenant_id:=other")
            .expect_err("Typesense clause injection must be rejected");

        assert!(err.to_string().contains("unsafe syntax"));
    }

    #[test]
    fn search_filter_rejects_non_ascii_input() {
        let err = validate_search_filter("category = '电子'")
            .expect_err("non-ASCII filters are rejected");

        assert!(err.to_string().contains("must be ASCII"));
    }
}
