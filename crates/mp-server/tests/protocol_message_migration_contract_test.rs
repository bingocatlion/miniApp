use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(relative_path: &str) -> String {
    fs::read_to_string(repo_root().join(relative_path))
        .unwrap_or_else(|err| panic!("read {relative_path}: {err}"))
}

fn production_source_before_tests(relative_path: &str) -> String {
    let source = read(relative_path);
    let parent = source.split("\n#[cfg(test)]").next().unwrap_or(&source);
    format!(
        "{parent}\n{}",
        child_module_production_sources(relative_path)
    )
}

/// Production sources of the child modules of `relative_path` (e.g. `foo.rs` -> `foo/*.rs`), sorted,
/// excluding the `tests` submodule. Lets static contracts keep covering code that a module split moved
/// into child files (Phase 2 refactor).
fn child_module_production_sources(relative_path: &str) -> String {
    let dir = repo_root().join(relative_path.trim_end_matches(".rs"));
    let Ok(entries) = fs::read_dir(&dir) else {
        return String::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|path| {
            fs::read_to_string(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_protocol_message_id_index_contract(relative_path: &str) {
    let content = read(relative_path);
    assert!(
        content.contains("protocol_messages"),
        "{relative_path} must target protocol_messages"
    );
    assert!(
        content.contains("protocol_message_id"),
        "{relative_path} must add or maintain protocol_message_id"
    );
    assert!(
        content.contains("idx_protocol_messages_app_protocol_message_id"),
        "{relative_path} must create the app_id/protocol_message_id lookup index"
    );
    assert!(
        content.contains("app_id") && content.contains("protocol_message_id"),
        "{relative_path} must keep the delete lookup scoped by app_id and protocol_message_id"
    );
}

fn assert_dialog_owner_identity_migration_contract(relative_path: &str) {
    let content = read(relative_path);
    assert!(
        content.contains("dialogs"),
        "{relative_path} must target dialogs"
    );
    assert!(
        content.contains("owner_user_id"),
        "{relative_path} must add or maintain owner_user_id"
    );
    assert!(
        content.contains("idx_dialogs_owner_user"),
        "{relative_path} must create the owner-scoped dialog lookup index"
    );
    assert!(
        content.contains("uq_dialogs_owner_identity"),
        "{relative_path} must create the owner-aware active dialog uniqueness guard"
    );
    assert!(
        content.contains("app_id")
            && content.contains("owner_user_id")
            && content.contains("peer_type")
            && content.contains("peer_id"),
        "{relative_path} must keep dialog identity scoped by app_id, owner_user_id, peer_type, peer_id"
    );
}

fn assert_legacy_app_zero_promotion_contract(relative_path: &str, target_token: &str) {
    let content = read(relative_path);
    assert!(
        content.contains("protocol_messages") && content.contains("dialogs"),
        "{relative_path} must migrate both historical messages and dialogs"
    );
    assert!(
        content.contains(target_token),
        "{relative_path} must require an explicit target_app_id parameter"
    );
    assert!(
        content.contains("app_id = 0")
            && (content.contains(&format!("app_id = {target_token}"))
                || content.contains("app_id = @target_app_id")),
        "{relative_path} must only promote legacy app_id=0 rows into the requested app scope"
    );
    assert!(
        content.contains("WHERE app_id = 0"),
        "{relative_path} must not rewrite already-scoped rows"
    );
    assert!(
        content.contains(&format!("{target_token} != 0"))
            || content.contains("@target_app_id != 0")
            || content.contains("target_app_id must be non-zero"),
        "{relative_path} must guard updates against accidental target_app_id=0"
    );
    assert!(
        content.contains("idx_protocol_messages_app_protocol_message_id")
            && content.contains("uq_dialogs_owner_identity"),
        "{relative_path} must leave lookup and owner identity indexes in place after promotion"
    );
}

fn assert_legacy_app_zero_smoke_contract(relative_path: &str, runner: &str) {
    let content = read(relative_path);
    assert!(
        content.contains("LEGACY_APP_ZERO_TARGET_APP_ID"),
        "{relative_path} must let operators override the non-zero target app"
    );
    assert!(
        content.contains(runner),
        "{relative_path} must execute through the expected database runner"
    );
    for expected in [
        "messages_zero",
        "messages_target",
        "messages_existing",
        "dialogs_zero",
        "dialogs_target",
        "dialogs_existing",
        "message_lookup_index",
        "dialog_identity_index",
    ] {
        assert!(
            content.contains(expected),
            "{relative_path} must assert {expected} in the true database smoke"
        );
    }
}

#[test]
fn protocol_message_id_migration_covers_all_sql_backends() {
    {
        let relative_path = "migrations-im/2026-06-21-000042_add_protocol_message_id_index_to_protocol_messages/up.sql";
        assert_protocol_message_id_index_contract(relative_path);
    }
}

#[test]
fn dialog_owner_identity_migration_covers_all_sql_backends() {
    {
        let relative_path = "migrations-im/2026-06-22-000001_add_owner_user_id_to_dialogs/up.sql";
        assert_dialog_owner_identity_migration_contract(relative_path);
    }
}

#[test]
fn sql_legacy_app_zero_promotion_scripts_have_safe_contract() {
    {
        let (relative_path, target_token) = (
            "scripts/migrations/postgres_promote_legacy_app_zero_messages_dialogs.sql",
            ":target_app_id",
        );
        assert_legacy_app_zero_promotion_contract(relative_path, target_token);
    }
}

#[test]
fn sql_legacy_app_zero_promotion_smoke_scripts_have_true_database_contract() {
    {
        let (relative_path, runner) = (
            "scripts/legacy-app-zero-postgres-migration-smoke.sh",
            "psql",
        );
        assert_legacy_app_zero_smoke_contract(relative_path, runner);
    }
}

#[test]
fn protocol_message_id_migrations_backfill_metadata_ids() {
    let postgres = read(
        "migrations-im/2026-06-21-000042_add_protocol_message_id_index_to_protocol_messages/up.sql",
    );

    assert!(
        postgres.contains("metadata->>'protocol_message_id'"),
        "PostgreSQL migration must backfill from JSONB metadata"
    );
}

#[test]
fn message_ops_handlers_do_not_call_legacy_dialog_delete_or_count() {
    let source = production_source_before_tests("src/messaging/message_ops_handlers.rs");

    assert!(
        !source.contains(".delete_dialog("),
        "production message handlers must use delete_dialog_for_owner for private dialogs"
    );
    assert!(
        !source.contains(".count_dialogs("),
        "production message handlers must use count_dialogs_for_owner for caller-scoped counts"
    );
}

#[test]
fn legacy_secret_chat_send_updates_dialog_repository_snapshot() {
    let source = production_source_before_tests("src/messaging/legacy_secret_chat_handlers.rs");

    assert!(
        source
            .contains("use crate::repository::dialog_repository::{DialogData, DialogRepository};"),
        "legacy secret chat handlers must depend on DialogRepository for dialog state snapshots"
    );
    assert!(
        source.contains("dialog_repo: Arc<dyn DialogRepository>"),
        "LegacySecretChatDeps must carry DialogRepository"
    );
    assert!(
        source.contains("fn upsert_secret_dialog_snapshot"),
        "secret encrypted sends must use a dedicated dialog snapshot helper"
    );
    assert!(
        source.contains("fn touch_secret_dialog_lifecycle_snapshots"),
        "secret chat request/accept/discard lifecycle must use a dedicated dialog snapshot touch helper"
    );
    assert!(
        source.contains("fn discard_secret_dialog_snapshots"),
        "secret chat discard with history deletion must use a dedicated dialog snapshot delete helper"
    );
    assert!(
        source.contains("upsert_secret_dialog_snapshot("),
        "messages.sendEncrypted/sendEncryptedFile/sendEncryptedService must refresh dialog snapshots"
    );
    assert!(
        source.contains("touch_secret_dialog_lifecycle_snapshots(&self.deps.dialog_repo"),
        "messages.requestEncryption/messages.acceptEncryption/messages.discardEncryption must refresh owner-scoped secret chat snapshots"
    );
    assert!(
        source.contains("discard_secret_dialog_snapshots(")
            && source.contains("&self.deps.dialog_repo")
            && source.contains("history_deleted"),
        "messages.discardEncryption delete_history=true must delete owner-scoped secret chat snapshots"
    );
    assert!(
        source.contains("delete_dialog_for_owner(")
            || source.contains("im secret dialog snapshot deleted"),
        "secret chat discard must delete owner-scoped dialog rows instead of leaving stale snapshots"
    );
    assert!(
        source.contains(r#"const SECRET_CHAT_PEER_TYPE: &str = "secret_chat";"#)
            && source.contains("peer_type: SECRET_CHAT_PEER_TYPE.to_string()"),
        "secret chat dialogs must use a dedicated peer_type constant instead of colliding with normal user dialogs"
    );
    assert!(
        source.contains("dialog_repo: Arc<dyn DialogRepository>,"),
        "register_legacy_secret_chat_handlers must receive the active DialogRepository"
    );
}

#[test]
fn protocol_storage_postgres_records_slow_query_observability() {
    let source = production_source_before_tests("src/messaging/protocol_storage.rs");

    assert!(
        source.contains("DEFAULT_PROTOCOL_STORAGE_SLOW_QUERY_MS"),
        "protocol storage must define an explicit slow query threshold default"
    );
    assert!(
        source.contains("PROTOCOL_STORAGE_SLOW_QUERY_MS"),
        "protocol storage slow query threshold must be configurable by environment"
    );
    assert!(
        source.contains("fn protocol_storage_operation_is_slow"),
        "protocol storage must keep slow query detection as a unit-testable helper"
    );
    assert!(
        source.contains("fn log_protocol_storage_slow_operation"),
        "protocol storage must have a dedicated slow query logging helper"
    );
    assert!(
        source.contains("\"protocol storage slow query\""),
        "protocol storage slow query logs must use a stable message for observability filters"
    );
    assert!(
        source.contains("op_name")
            && source.contains("elapsed_ms")
            && source.contains("threshold_ms"),
        "protocol storage slow query logs must include operation name and timing fields"
    );
    assert!(
        source.contains("self.run_blocking(\"protocol_storage.postgres."),
        "Postgres protocol storage operations must pass stable sanitized operation names into run_blocking"
    );
    assert!(
        !source.contains("sql_query(statement).execute(&mut conn).map_err"),
        "Postgres protocol storage slow query logging must remain outside raw SQL strings"
    );
}

#[test]
fn dialog_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/dialog_repository.rs");
    assert!(
        shared_source.contains("DEFAULT_DIALOG_REPOSITORY_SLOW_QUERY_MS"),
        "dialog repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("DIALOG_REPOSITORY_SLOW_QUERY_MS"),
        "dialog repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn dialog_repository_operation_is_slow"),
        "dialog repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_dialog_repository_slow_operation"),
        "dialog repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "dialog repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "dialog repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    {
        let (backend, relative_path) = ("diesel", "src/repository/diesel_impl/dialog.rs");
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("fn observe_slow_query"),
            "{relative_path} must wrap DialogRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_dialog_repository_slow_operation"),
            "{relative_path} must reuse the shared dialog repository slow-query helper"
        );
        assert!(
            source.contains(&format!("\"dialog_repository.{backend}.upsert_dialog\"")),
            "{relative_path} must record sanitized {backend} upsert operation names"
        );
        assert!(
            source.contains(&format!(
                "\"dialog_repository.{backend}.list_all_dialogs_for_owner\""
            )),
            "{relative_path} must record sanitized {backend} owner list operation names"
        );
        assert!(
            source.contains(&format!(
                "\"dialog_repository.{backend}.delete_dialog_for_owner\""
            )),
            "{relative_path} must record sanitized {backend} owner delete operation names"
        );
        assert!(
            !source.contains("notify_settings,")
                || !source.contains("tracing::warn!(notify_settings"),
            "{relative_path} must not log dialog notification payloads in slow-query records"
        );
    }
}

#[test]
fn message_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/traits.rs");
    assert!(
        shared_source.contains("DEFAULT_MESSAGE_REPOSITORY_SLOW_QUERY_MS"),
        "message repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("MESSAGE_REPOSITORY_SLOW_QUERY_MS"),
        "message repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn message_repository_operation_is_slow"),
        "message repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_message_repository_slow_operation"),
        "message repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "message repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "message repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    {
        let (backend, relative_path) = ("diesel", "src/repository/diesel_impl/message.rs");
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async MessageRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_message_repository_slow_operation"),
            "{relative_path} must reuse the shared message repository slow-query helper"
        );
        assert!(
            source.contains(&format!("\"message_repository.{backend}.create\"")),
            "{relative_path} must record sanitized {backend} create operation names"
        );
        assert!(
            source.contains(&format!(
                "\"message_repository.{backend}.find_by_protocol_message_ids\""
            )),
            "{relative_path} must record sanitized {backend} protocol id lookup operation names"
        );
        assert!(
            source.contains(&format!(
                "\"message_repository.{backend}.delete_by_protocol_message_ids\""
            )),
            "{relative_path} must record sanitized {backend} protocol id delete operation names"
        );
        assert!(
            source.contains(&format!(
                "\"message_repository.{backend}.load_user_offline_messages\""
            )),
            "{relative_path} must record sanitized {backend} offline load operation names"
        );
        assert!(
            !source.contains("tracing::warn!(content")
                && !source.contains("tracing::warn!(metadata")
                && !source.contains("tracing::warn!(payload_json")
                && !source.contains("tracing::warn!(message"),
            "{relative_path} must not log message content, metadata, or offline payloads in slow-query records"
        );
    }
}

#[test]
fn admin_log_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/chat_channel_traits.rs");
    assert!(
        shared_source.contains("DEFAULT_ADMIN_LOG_REPOSITORY_SLOW_QUERY_MS"),
        "admin log repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("ADMIN_LOG_REPOSITORY_SLOW_QUERY_MS"),
        "admin log repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn admin_log_repository_operation_is_slow"),
        "admin log repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_admin_log_repository_slow_operation"),
        "admin log repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "admin log repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "admin log repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    {
        let (backend, relative_path) = ("diesel", "src/repository/diesel_impl/admin_log.rs");
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async AdminLogRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_admin_log_repository_slow_operation"),
            "{relative_path} must reuse the shared admin log repository slow-query helper"
        );
        assert!(
            source.contains(&format!("\"admin_log_repository.{backend}.create\"")),
            "{relative_path} must record sanitized {backend} create operation names"
        );
        assert!(
            source.contains(&format!("\"admin_log_repository.{backend}.list_by_peer\"")),
            "{relative_path} must record sanitized {backend} peer list operation names"
        );
        assert!(
            !source.contains("tracing::warn!(action_data")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log admin action payloads, backend filters, or storage keys"
        );
    }
}

#[test]
fn feed_interaction_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/chat_channel_traits.rs");
    assert!(
        shared_source.contains("DEFAULT_FEED_INTERACTION_REPOSITORY_SLOW_QUERY_MS"),
        "feed interaction repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("FEED_INTERACTION_REPOSITORY_SLOW_QUERY_MS"),
        "feed interaction repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn feed_interaction_repository_operation_is_slow"),
        "feed interaction repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_feed_interaction_repository_slow_operation"),
        "feed interaction repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "feed interaction repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "feed interaction repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/feed_interaction.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async FeedInteractionRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_feed_interaction_repository_slow_operation"),
            "{relative_path} must reuse the shared feed interaction repository slow-query helper"
        );
        for method in [
            "bind_message_feed",
            "get_message_feed",
            "list_message_feeds",
            "get_post_interaction",
            "set_post_favorite",
            "create_post_share",
            "get_author_follow_state",
            "set_author_follow",
        ] {
            assert!(
                source.contains(&format!(
                    "\"feed_interaction_repository.{backend}.{method}\""
                )),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(feed_id")
                && !source.contains("tracing::warn!(user_id")
                && !source.contains("tracing::warn!(author_id")
                && !source.contains("tracing::warn!(channel_id")
                && !source.contains("tracing::warn!(message_id")
                && !source.contains("tracing::warn!(source_channel_id")
                && !source.contains("tracing::warn!(source_message_id")
                && !source.contains("tracing::warn!(target")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key")
                && !source.contains("tracing::warn!(compound_id"),
            "{relative_path} must not log feed ids, actor ids, backend filters, or storage keys"
        );
    }
}

#[test]
fn chat_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/chat_channel_traits.rs");
    assert!(
        shared_source.contains("DEFAULT_CHAT_REPOSITORY_SLOW_QUERY_MS"),
        "chat repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("CHAT_REPOSITORY_SLOW_QUERY_MS"),
        "chat repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn chat_repository_operation_is_slow"),
        "chat repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_chat_repository_slow_operation"),
        "chat repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "chat repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "chat repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/chat_channel.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async ChatRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_chat_repository_slow_operation"),
            "{relative_path} must reuse the shared chat repository slow-query helper"
        );
        for method in [
            "find_by_id",
            "create",
            "update",
            "soft_delete",
            "list_by_user",
            "search",
            "increment_pts",
            "update_participant_count",
        ] {
            assert!(
                source.contains(&format!("\"chat_repository.{backend}.{method}\"")),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(title")
                && !source.contains("tracing::warn!(about")
                && !source.contains("tracing::warn!(creator_id")
                && !source.contains("tracing::warn!(user_id")
                && !source.contains("tracing::warn!(chat_id")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log chat titles, search text, actor ids, backend filters, or storage keys"
        );
    }
}

#[test]
fn channel_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/chat_channel_traits.rs");
    assert!(
        shared_source.contains("DEFAULT_CHANNEL_REPOSITORY_SLOW_QUERY_MS"),
        "channel repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("CHANNEL_REPOSITORY_SLOW_QUERY_MS"),
        "channel repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn channel_repository_operation_is_slow"),
        "channel repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_channel_repository_slow_operation"),
        "channel repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "channel repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "channel repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/chat_channel.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async ChannelRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_channel_repository_slow_operation"),
            "{relative_path} must reuse the shared channel repository slow-query helper"
        );
        for method in [
            "find_by_id",
            "list_by_ids",
            "find_by_username",
            "create",
            "update",
            "soft_delete",
            "username_exists",
            "increment_pts",
            "update_participant_count",
            "search",
        ] {
            assert!(
                source.contains(&format!("\"channel_repository.{backend}.{method}\"")),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(title")
                && !source.contains("tracing::warn!(about")
                && !source.contains("tracing::warn!(username")
                && !source.contains("tracing::warn!(creator_id")
                && !source.contains("tracing::warn!(channel_id")
                && !source.contains("tracing::warn!(invite_link")
                && !source.contains("tracing::warn!(admin_rights")
                && !source.contains("tracing::warn!(banned_rights")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log channel titles, usernames, rights, actor ids, backend filters, or storage keys"
        );
    }
}

#[test]
fn chat_participant_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/chat_channel_traits.rs");
    assert!(
        shared_source.contains("DEFAULT_CHAT_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS"),
        "chat participant repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("CHAT_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS"),
        "chat participant repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn chat_participant_repository_operation_is_slow"),
        "chat participant repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_chat_participant_repository_slow_operation"),
        "chat participant repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "chat participant repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "chat participant repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/chat_channel.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async ChatParticipantRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_chat_participant_repository_slow_operation"),
            "{relative_path} must reuse the shared chat participant repository slow-query helper"
        );
        for method in [
            "add",
            "remove",
            "get",
            "list_by_chat",
            "count",
            "update_role",
            "is_member",
        ] {
            assert!(
                source.contains(&format!(
                    "\"chat_participant_repository.{backend}.{method}\""
                )),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(chat_id")
                && !source.contains("tracing::warn!(user_id")
                && !source.contains("tracing::warn!(inviter_id")
                && !source.contains("tracing::warn!(role")
                && !source.contains("tracing::warn!(admin_rights")
                && !source.contains("tracing::warn!(banned_rights")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log chat participant ids, roles, rights, backend filters, or storage keys"
        );
    }
}

#[test]
fn channel_participant_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/chat_channel_traits.rs");
    assert!(
        shared_source.contains("DEFAULT_CHANNEL_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS"),
        "channel participant repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("CHANNEL_PARTICIPANT_REPOSITORY_SLOW_QUERY_MS"),
        "channel participant repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn channel_participant_repository_operation_is_slow"),
        "channel participant repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_channel_participant_repository_slow_operation"),
        "channel participant repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "channel participant repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "channel participant repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/chat_channel.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async ChannelParticipantRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_channel_participant_repository_slow_operation"),
            "{relative_path} must reuse the shared channel participant repository slow-query helper"
        );
        for method in [
            "add",
            "remove",
            "get",
            "list_by_channel",
            "list_by_user",
            "count",
            "update_role",
            "set_banned",
            "is_member",
        ] {
            assert!(
                source.contains(&format!(
                    "\"channel_participant_repository.{backend}.{method}\""
                )),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(channel_id")
                && !source.contains("tracing::warn!(user_id")
                && !source.contains("tracing::warn!(inviter_id")
                && !source.contains("tracing::warn!(role")
                && !source.contains("tracing::warn!(admin_rights")
                && !source.contains("tracing::warn!(banned_rights")
                && !source.contains("tracing::warn!(banned_until")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log channel participant ids, roles, rights, bans, backend filters, or storage keys"
        );
    }
}

#[test]
fn forum_topic_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/chat_channel_traits.rs");
    assert!(
        shared_source.contains("DEFAULT_FORUM_TOPIC_REPOSITORY_SLOW_QUERY_MS"),
        "forum topic repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("FORUM_TOPIC_REPOSITORY_SLOW_QUERY_MS"),
        "forum topic repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn forum_topic_repository_operation_is_slow"),
        "forum topic repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_forum_topic_repository_slow_operation"),
        "forum topic repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "forum topic repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "forum topic repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/chat_channel.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async ForumTopicRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_forum_topic_repository_slow_operation"),
            "{relative_path} must reuse the shared forum topic repository slow-query helper"
        );
        for method in [
            "find_by_id",
            "create",
            "update",
            "delete",
            "list_by_channel",
            "count",
        ] {
            assert!(
                source.contains(&format!("\"forum_topic_repository.{backend}.{method}\"")),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(id")
                && !source.contains("tracing::warn!(topic")
                && !source.contains("tracing::warn!(channel_id")
                && !source.contains("tracing::warn!(creator_id")
                && !source.contains("tracing::warn!(title")
                && !source.contains("tracing::warn!(icon_color")
                && !source.contains("tracing::warn!(icon_emoji_id")
                && !source.contains("tracing::warn!(pinned")
                && !source.contains("tracing::warn!(closed")
                && !source.contains("tracing::warn!(message_count")
                && !source.contains("tracing::warn!(last_message_id")
                && !source.contains("tracing::warn!(pagination")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log forum topic ids, titles, status fields, backend filters, or storage keys"
        );
    }
}

#[test]
fn admin_bot_account_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/traits.rs");
    assert!(
        shared_source.contains("DEFAULT_ADMIN_BOT_ACCOUNT_REPOSITORY_SLOW_QUERY_MS"),
        "admin bot account repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("ADMIN_BOT_ACCOUNT_REPOSITORY_SLOW_QUERY_MS"),
        "admin bot account repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn admin_bot_account_repository_operation_is_slow"),
        "admin bot account repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_admin_bot_account_repository_slow_operation"),
        "admin bot account repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "admin bot account repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "admin bot account repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/admin_bot_account.rs")]
    {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async AdminBotAccountRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_admin_bot_account_repository_slow_operation"),
            "{relative_path} must reuse the shared admin bot account repository slow-query helper"
        );
        for method in ["list", "upsert", "update_status"] {
            assert!(
                source.contains(&format!(
                    "\"admin_bot_account_repository.{backend}.{method}\""
                )),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(tenant_id")
                && !source.contains("tracing::warn!(username")
                && !source.contains("tracing::warn!(display_name")
                && !source.contains("tracing::warn!(capabilities")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(pagination")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log tenant, bot identity, capability, backend filter, or storage key data"
        );
    }
}

#[test]
fn tenant_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/traits.rs");
    assert!(
        shared_source.contains("DEFAULT_TENANT_REPOSITORY_SLOW_QUERY_MS"),
        "tenant repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("TENANT_REPOSITORY_SLOW_QUERY_MS"),
        "tenant repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn tenant_repository_operation_is_slow"),
        "tenant repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_tenant_repository_slow_operation"),
        "tenant repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "tenant repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "tenant repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/tenant.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async TenantRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_tenant_repository_slow_operation"),
            "{relative_path} must reuse the shared tenant repository slow-query helper"
        );
        for method in [
            "find_by_id",
            "find_by_domain",
            "create",
            "update",
            "delete",
            "list",
        ] {
            assert!(
                source.contains(&format!("\"tenant_repository.{backend}.{method}\"")),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(tenant_id")
                && !source.contains("tracing::warn!(id")
                && !source.contains("tracing::warn!(domain")
                && !source.contains("tracing::warn!(name")
                && !source.contains("tracing::warn!(search")
                && !source.contains("tracing::warn!(status")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(pagination")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log tenant identity, filter, query, pagination, or storage key data"
        );
    }
}

#[test]
fn tenant_app_mapping_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/traits.rs");
    assert!(
        shared_source.contains("DEFAULT_TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS"),
        "tenant app mapping repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS"),
        "tenant app mapping repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn tenant_app_mapping_repository_operation_is_slow"),
        "tenant app mapping repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_tenant_app_mapping_repository_slow_operation"),
        "tenant app mapping repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "tenant app mapping repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "tenant app mapping repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/tenant_app_mapping.rs")]
    {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async TenantAppMappingRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_tenant_app_mapping_repository_slow_operation"),
            "{relative_path} must reuse the shared tenant app mapping repository slow-query helper"
        );
        for method in ["list", "upsert", "delete", "list_negative_app_ids"] {
            assert!(
                source.contains(&format!(
                    "\"tenant_app_mapping_repository.{backend}.{method}\""
                )),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(tenant_id")
                && !source.contains("tracing::warn!(app_id")
                && !source.contains("tracing::warn!(label")
                && !source.contains("tracing::warn!(search")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(pagination")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log tenant identity, app identity, labels, filters, pagination, queries, or storage keys"
        );
    }
}

#[test]
fn auth_refresh_session_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/traits.rs");
    assert!(
        shared_source.contains("DEFAULT_AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS"),
        "auth refresh session repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS"),
        "auth refresh session repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn auth_refresh_session_repository_operation_is_slow"),
        "auth refresh session repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_auth_refresh_session_repository_slow_operation"),
        "auth refresh session repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "auth refresh session repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "auth refresh session repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [(
        "diesel",
        "src/repository/diesel_impl/auth_refresh_session.rs",
    )] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async AuthRefreshSessionRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_auth_refresh_session_repository_slow_operation"),
            "{relative_path} must reuse the shared auth refresh session repository slow-query helper"
        );
        for method in [
            "upsert",
            "touch",
            "revoke_by_hash",
            "revoke_for_user",
            "get_by_token_prefix",
            "list",
        ] {
            assert!(
                source.contains(&format!(
                    "\"auth_refresh_session_repository.{backend}.{method}\""
                )),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(token_hash")
                && !source.contains("tracing::warn!(token_prefix")
                && !source.contains("tracing::warn!(tenant_id")
                && !source.contains("tracing::warn!(user_id")
                && !source.contains("tracing::warn!(client_ip")
                && !source.contains("tracing::warn!(ip")
                && !source.contains("tracing::warn!(user_agent")
                && !source.contains("tracing::warn!(platform_id")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(pagination")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log refresh token identity, user identity, device metadata, filters, pagination, queries, or storage keys"
        );
    }
}

#[test]
fn user_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/traits.rs");
    assert!(
        shared_source.contains("DEFAULT_USER_REPOSITORY_SLOW_QUERY_MS"),
        "user repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("USER_REPOSITORY_SLOW_QUERY_MS"),
        "user repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn user_repository_operation_is_slow"),
        "user repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_user_repository_slow_operation"),
        "user repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "user repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "user repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/user.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async UserRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_user_repository_slow_operation"),
            "{relative_path} must reuse the shared user repository slow-query helper"
        );
        for method in [
            "find_by_id",
            "find_by_username_global",
            "find_by_username",
            "find_by_email",
            "create",
            "update",
            "update_username",
            "soft_delete",
            "list",
            "username_exists",
            "email_exists",
        ] {
            assert!(
                source.contains(&format!("\"user_repository.{backend}.{method}\"")),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(user_id")
                && !source.contains("tracing::warn!(id")
                && !source.contains("tracing::warn!(tenant_id")
                && !source.contains("tracing::warn!(username")
                && !source.contains("tracing::warn!(email")
                && !source.contains("tracing::warn!(phone")
                && !source.contains("tracing::warn!(password")
                && !source.contains("tracing::warn!(real_name")
                && !source.contains("tracing::warn!(avatar")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(pagination")
                && !source.contains("tracing::warn!(search")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log user identity, tenant identity, profile fields, filters, pagination, queries, or storage keys"
        );
    }
}

#[test]
fn menu_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/traits.rs");
    assert!(
        shared_source.contains("DEFAULT_MENU_REPOSITORY_SLOW_QUERY_MS"),
        "menu repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("MENU_REPOSITORY_SLOW_QUERY_MS"),
        "menu repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn menu_repository_operation_is_slow"),
        "menu repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_menu_repository_slow_operation"),
        "menu repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "menu repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "menu repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/menu.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async MenuRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_menu_repository_slow_operation"),
            "{relative_path} must reuse the shared menu repository slow-query helper"
        );
        for method in [
            "find_by_id",
            "find_by_tenant",
            "find_children",
            "create",
            "update",
            "soft_delete",
            "list",
        ] {
            assert!(
                source.contains(&format!("\"menu_repository.{backend}.{method}\"")),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(menu")
                && !source.contains("tracing::warn!(id")
                && !source.contains("tracing::warn!(tenant_id")
                && !source.contains("tracing::warn!(parent_id")
                && !source.contains("tracing::warn!(path")
                && !source.contains("tracing::warn!(name")
                && !source.contains("tracing::warn!(component")
                && !source.contains("tracing::warn!(redirect")
                && !source.contains("tracing::warn!(title")
                && !source.contains("tracing::warn!(icon")
                && !source.contains("tracing::warn!(frame_src")
                && !source.contains("tracing::warn!(permission_code")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(pagination")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log menu identity, tenant identity, route fields, filters, pagination, queries, or storage keys"
        );
    }
}

#[test]
fn file_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/traits.rs");
    assert!(
        shared_source.contains("DEFAULT_FILE_REPOSITORY_SLOW_QUERY_MS"),
        "file repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("FILE_REPOSITORY_SLOW_QUERY_MS"),
        "file repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn file_repository_operation_is_slow"),
        "file repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_file_repository_slow_operation"),
        "file repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "file repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "file repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/file.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async FileRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_file_repository_slow_operation"),
            "{relative_path} must reuse the shared file repository slow-query helper"
        );
        for method in [
            "find_by_id",
            "find_by_file_id",
            "find_by_md5",
            "create",
            "update",
            "update_uploaded_parts",
            "soft_delete",
            "list",
            "list_by_uploader",
        ] {
            assert!(
                source.contains(&format!("\"file_repository.{backend}.{method}\"")),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(file_id")
                && !source.contains("tracing::warn!(id")
                && !source.contains("tracing::warn!(app_id")
                && !source.contains("tracing::warn!(uploader_id")
                && !source.contains("tracing::warn!(bucket")
                && !source.contains("tracing::warn!(md5")
                && !source.contains("tracing::warn!(hash")
                && !source.contains("tracing::warn!(original_name")
                && !source.contains("tracing::warn!(storage_path")
                && !source.contains("tracing::warn!(multipart_upload_id")
                && !source.contains("tracing::warn!(encryption_key")
                && !source.contains("tracing::warn!(source_uuid")
                && !source.contains("tracing::warn!(source_file_id")
                && !source.contains("tracing::warn!(cover_file_id")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(pagination")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log file identity, tenant/user identity, object storage fields, hashes, encryption data, filters, pagination, queries, or storage keys"
        );
    }
}

#[test]
fn document_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/traits.rs");
    assert!(
        shared_source.contains("DEFAULT_DOCUMENT_REPOSITORY_SLOW_QUERY_MS"),
        "document repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("DOCUMENT_REPOSITORY_SLOW_QUERY_MS"),
        "document repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn document_repository_operation_is_slow"),
        "document repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_document_repository_slow_operation"),
        "document repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "document repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "document repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/document.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async DocumentRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_document_repository_slow_operation"),
            "{relative_path} must reuse the shared document repository slow-query helper"
        );
        for method in [
            "find_by_id",
            "find_by_document_id",
            "find_by_file_id",
            "create",
            "update",
            "soft_delete",
            "list",
            "list_by_creator",
        ] {
            assert!(
                source.contains(&format!("\"document_repository.{backend}.{method}\"")),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(document_id")
                && !source.contains("tracing::warn!(file_id")
                && !source.contains("tracing::warn!(id")
                && !source.contains("tracing::warn!(app_id")
                && !source.contains("tracing::warn!(creator_id")
                && !source.contains("tracing::warn!(decrypt_key")
                && !source.contains("tracing::warn!(metadata")
                && !source.contains("tracing::warn!(description")
                && !source.contains("tracing::warn!(doc_type")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(pagination")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log document identity, tenant/user identity, document metadata, filters, pagination, queries, or storage keys"
        );
    }
}

#[test]
fn contact_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/chat_channel_traits.rs");
    assert!(
        shared_source.contains("DEFAULT_CONTACT_REPOSITORY_SLOW_QUERY_MS"),
        "contact repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("CONTACT_REPOSITORY_SLOW_QUERY_MS"),
        "contact repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn contact_repository_operation_is_slow"),
        "contact repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_contact_repository_slow_operation"),
        "contact repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "contact repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "contact repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/contact.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async ContactRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_contact_repository_slow_operation"),
            "{relative_path} must reuse the shared contact repository slow-query helper"
        );
        for method in [
            "add_contacts",
            "get_contacts",
            "remove_contacts",
            "has_contact",
            "block_users",
            "unblock_users",
            "get_blocked_users",
            "is_blocked",
            "set_privacy_rules",
            "get_privacy_rules",
        ] {
            assert!(
                source.contains(&format!("\"contact_repository.{backend}.{method}\"")),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(user_id")
                && !source.contains("tracing::warn!(owner_user_id")
                && !source.contains("tracing::warn!(contact_user_id")
                && !source.contains("tracing::warn!(blocked_user_id")
                && !source.contains("tracing::warn!(app_id")
                && !source.contains("tracing::warn!(privacy_key")
                && !source.contains("tracing::warn!(rule")
                && !source.contains("tracing::warn!(user_ids")
                && !source.contains("tracing::warn!(chat_ids")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key"),
            "{relative_path} must not log contact identity, tenant/user identity, privacy rule payloads, filters, queries, or storage keys"
        );
    }
}

#[test]
fn casbin_repository_records_slow_query_observability_for_real_backends() {
    let shared_source = production_source_before_tests("src/repository/traits.rs");
    assert!(
        shared_source.contains("DEFAULT_CASBIN_REPOSITORY_SLOW_QUERY_MS"),
        "casbin repository must define an explicit slow query threshold default"
    );
    assert!(
        shared_source.contains("CASBIN_REPOSITORY_SLOW_QUERY_MS"),
        "casbin repository slow query threshold must be configurable by environment"
    );
    assert!(
        shared_source.contains("fn casbin_repository_operation_is_slow"),
        "casbin repository must keep slow query detection as a unit-testable helper"
    );
    assert!(
        shared_source.contains("fn log_casbin_repository_slow_operation"),
        "casbin repository must have a dedicated slow query logging helper"
    );
    assert!(
        shared_source.contains("\"repository slow query\""),
        "casbin repository slow query logs must use a stable message for observability filters"
    );
    assert!(
        shared_source.contains("backend")
            && shared_source.contains("repository")
            && shared_source.contains("op_name")
            && shared_source.contains("elapsed_ms")
            && shared_source.contains("threshold_ms"),
        "casbin repository slow query logs must include sanitized backend/repository/op/timing fields"
    );

    for (backend, relative_path) in [("diesel", "src/repository/diesel_impl/casbin.rs")] {
        let source = production_source_before_tests(relative_path);
        assert!(
            source.contains("async fn observe_slow_query"),
            "{relative_path} must wrap async CasbinRepository entry points in a local observer"
        );
        assert!(
            source.contains("log_casbin_repository_slow_operation"),
            "{relative_path} must reuse the shared casbin repository slow-query helper"
        );
        for method in [
            "get_roles_for_user",
            "add_role_for_user",
            "remove_role_for_user",
            "load_policies",
            "save_policy",
            "save_policies",
            "remove_policy",
            "remove_policies",
            "clear_policies",
            "remove_filtered_policies",
            "find_policies",
            "get_roles_in_domain",
            "get_users_for_role",
            "has_policy",
            "get_policies_for_role",
        ] {
            assert!(
                source.contains(&format!("\"casbin_repository.{backend}.{method}\"")),
                "{relative_path} must record sanitized {backend} {method} operation names"
            );
        }
        assert!(
            !source.contains("tracing::warn!(user_id")
                && !source.contains("tracing::warn!(role")
                && !source.contains("tracing::warn!(domain")
                && !source.contains("tracing::warn!(ptype")
                && !source.contains("tracing::warn!(rule")
                && !source.contains("tracing::warn!(filter")
                && !source.contains("tracing::warn!(field_values")
                && !source.contains("tracing::warn!(v0")
                && !source.contains("tracing::warn!(v1")
                && !source.contains("tracing::warn!(v2")
                && !source.contains("tracing::warn!(v3")
                && !source.contains("tracing::warn!(v4")
                && !source.contains("tracing::warn!(v5")
                && !source.contains("tracing::warn!(query")
                && !source.contains("tracing::warn!(key")
                && !source.contains("tracing::warn!(CASBIN_POLICIES_KEY"),
            "{relative_path} must not log Casbin subjects, roles, domains, policy fields, filters, queries, or storage keys"
        );
    }
}
