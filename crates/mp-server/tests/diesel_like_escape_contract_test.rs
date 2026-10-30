use std::fs;

#[test]
fn diesel_search_filters_escape_like_literals() {
    let root = env!("CARGO_MANIFEST_DIR");

    for path in [
        "src/repository/diesel_impl/chat_channel.rs",
        "src/repository/diesel_impl/tenant.rs",
        "src/repository/diesel_impl/user.rs",
        "src/repository/diesel_impl/matchmaking.rs",
    ] {
        let source = fs::read_to_string(format!("{}/{}", root, path)).expect("read source");
        assert!(
            source.contains("escape_like_contains_pattern"),
            "{} should use the shared like escape helper",
            path
        );
        assert!(
            source.contains(".escape(") && source.contains("\\\\"),
            "{} should escape LIKE patterns with a backslash",
            path
        );
    }
}
