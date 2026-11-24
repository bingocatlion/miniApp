use std::{fs, path::Path};

fn read_source(relative_path: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(relative_path))
        .unwrap_or_else(|err| panic!("failed to read {relative_path}: {err}"))
}

#[test]
fn search_adapters_validate_filters_before_forwarding_to_engines() {
    let typesense = read_source("src/search/typesense_impl.rs");
    assert!(
        typesense.contains("render_filter(request.filters.as_ref(), SearchBackend::Typesense)?"),
        "Typesense keyword search must compile the typed filter before forwarding filter_by"
    );
    assert!(
        typesense.contains("filter_by,"),
        "Typesense keyword search must forward the sanitized filter variable"
    );
    assert!(
        !typesense.contains("filter_by: request.filters.clone()"),
        "Typesense keyword search must not forward raw request.filters"
    );
    assert!(
        typesense.contains("render_filter(query.filter.as_ref(), SearchBackend::Typesense)"),
        "Typesense vector filter validation must use the same typed filter gate"
    );

    let meilisearch = read_source("src/search/meilisearch_impl.rs");
    assert!(
        meilisearch
            .contains("render_filter(request.filters.as_ref(), SearchBackend::Meilisearch)?"),
        "Meilisearch keyword search must compile the typed filter before with_filter"
    );
    assert!(
        meilisearch.contains("if let Some(filters) = filters.as_deref()"),
        "Meilisearch keyword search must only pass sanitized filters to with_filter"
    );
    assert!(
        !meilisearch.contains("if let Some(filters) = &request.filters"),
        "Meilisearch keyword search must not pass raw request.filters to with_filter"
    );
    assert!(
        meilisearch.contains("render_filter(_query.filter.as_ref(), SearchBackend::Meilisearch)?"),
        "Meilisearch vector search must compile the typed filter before JSON forwarding"
    );
}

#[test]
fn shared_search_filter_gate_rejects_query_language_escape_hatches() {
    let filter_safety = read_source("src/search/filter_safety.rs");
    for required in [
        "MAX_FILTER_LEN",
        "search filter must be ASCII",
        "\":filter=\"",
        "\":k=\"",
        "\";\"",
        "\"--\"",
        "\"/*\"",
        "\"vector_query\"",
    ] {
        assert!(
            filter_safety.contains(required),
            "shared search filter gate must contain `{required}`"
        );
    }
    let builder = read_source("src/search/filter_builder.rs");
    assert!(builder.contains("validate_generated_filter(&filter)"));
    let models = read_source("src/search/models.rs");
    assert!(models.contains("pub(crate) filters: Option<FilterBuilder>"));
    assert!(models.contains("pub(crate) filter: Option<FilterBuilder>"));
    assert!(models.contains("deserialize_with = \"reject_wire_filter\""));
}
