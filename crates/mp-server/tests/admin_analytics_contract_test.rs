use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn admin_analytics_handlers_do_not_reintroduce_string_concatenated_sql_filters() {
    let source = fs::read_to_string(repo_root().join("src/api/admin_impl/admin_analytics.rs"))
        .expect("read admin analytics source");
    for forbidden in [
        "SELECT COUNT(*) AS count FROM messages",
        "SELECT SUM(f.file_size) AS total FROM files",
        "AND m.app_id = {}",
        "AND f.app_id = {}",
        "AND u.tenant_id = '{}'",
        "created_at >= '{}'",
        "created_at < '{}'",
        "to_range_bounds(",
    ] {
        assert!(
            !source.contains(forbidden),
            "admin_analytics.rs must not contain `{forbidden}` because analytics filters must stay parameterized or Diesel-structured"
        );
    }
}
