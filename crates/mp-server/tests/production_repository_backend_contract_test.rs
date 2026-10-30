use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn production_source(relative_path: &str) -> String {
    let source = fs::read_to_string(repo_root().join(relative_path))
        .unwrap_or_else(|err| panic!("read {relative_path}: {err}"));
    source
}

fn source_section(source: &str, start: &str, end: &str) -> String {
    let start_idx = source
        .find(start)
        .unwrap_or_else(|| panic!("missing section start: {start}"));
    let tail = &source[start_idx..];
    let end_idx = tail
        .find(end)
        .unwrap_or_else(|| panic!("missing section end: {end}"));
    tail[..end_idx].to_string()
}

#[test]
fn database_manager_does_not_route_production_repositories_to_state_backed_impls() {
    let source = production_source("src/repository/mod.rs");
    let manager_impl = source_section(&source, "impl DatabaseManager {", "#[cfg(test)]");
    let backend_impl = source_section(
        &source,
        "impl DatabaseBackend {",
        "fn runtime_backend_hint()",
    );

    assert!(
        !manager_impl.contains("StateBacked"),
        "DatabaseManager production routing must not instantiate state-backed repositories"
    );
    assert!(
        !manager_impl.contains("DatabaseBackend::State"),
        "DatabaseManager runtime backend routing must not expose a state-backed production option"
    );
    assert!(
        !backend_impl.contains("\"state\""),
        "DATABASE_BACKEND parser must not accept state-backed aliases for production routing"
    );
}
