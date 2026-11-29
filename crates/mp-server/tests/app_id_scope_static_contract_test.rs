use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn production_source_before_tests(relative_path: &str) -> String {
    let source = fs::read_to_string(repo_root().join(relative_path))
        .unwrap_or_else(|err| panic!("read {relative_path}: {err}"));
    let parent = source.split("\nmod tests").next().unwrap_or(&source);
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

fn assert_absent(relative_path: &str, forbidden: &str, reason: &str) {
    let source = production_source_before_tests(relative_path);
    assert!(
        !source.contains(forbidden),
        "{relative_path} must not contain `{forbidden}`: {reason}"
    );
}

#[test]
fn message_and_dialog_handlers_do_not_fall_back_to_raw_app_zero() {
    for forbidden in [
        "context.app_id().unwrap_or(0)",
        "context.app_id().filter(|value| *value > 0).unwrap_or(0)",
        "normalized_context_app_id(context).unwrap_or(0)",
        "let context_app_id = app_id.unwrap_or(0)",
    ] {
        assert_absent(
            "src/messaging/message_ops_handlers.rs",
            forbidden,
            "message/dialog writes and Updates must use normalized_context_app_id so missing or zero context cannot allocate app_id=0 production state",
        );
    }
}

#[test]
fn e2ee_service_notification_dialogs_use_normalized_app_scope() {
    assert_absent(
        "src/messaging/e2ee_handlers.rs",
        "context.app_id().unwrap_or(0)",
        "OPK-low service notification dialog snapshots must not write app_id=0 when the request context lacks a positive app_id",
    );
}

#[test]
fn updates_rpc_handlers_do_not_read_or_diff_against_raw_app_zero() {
    assert_absent(
        "src/messaging/updates_handlers.rs",
        "context.app_id().unwrap_or(0)",
        "updates.getState and updates.getDifference must use a normalized non-zero app scope so missing or zero context cannot read app_id=0 state",
    );
}

#[test]
fn file_upload_handlers_do_not_fall_back_to_raw_app_zero() {
    for (relative_path, forbidden) in [
        (
            "src/api/file.rs",
            ".filter(|v| *v > 0)\n        .unwrap_or(0)",
        ),
        (
            "src/messaging/file_gateway_handlers.rs",
            "normalized_context_app_id(context).unwrap_or(0)",
        ),
        (
            "src/messaging/upload_compat_handlers.rs",
            "context.app_id().filter(|value| *value > 0).unwrap_or(0)",
        ),
    ] {
        assert_absent(
            relative_path,
            forbidden,
            "file metadata, quota, multipart, and legacy upload paths must use a normalized non-zero app scope",
        );
    }
}

#[test]
fn legacy_secret_chat_handlers_do_not_fall_back_to_raw_app_zero() {
    assert_absent(
        "src/messaging/legacy_secret_chat_handlers.rs",
        "context.app_id().filter(|value| *value > 0).unwrap_or(0)",
        "legacy secret chat sessions, dialog snapshots, and QTS updates must use a normalized non-zero app scope",
    );
}

#[test]
fn channel_handlers_do_not_fall_back_to_raw_app_zero() {
    assert_absent(
        "src/messaging/channel_handlers.rs",
        "normalized_context_app_id(context).unwrap_or(0)",
        "channel creation, channel message lookup, and channel search must use a normalized non-zero app scope",
    );
}

#[test]
fn contacts_users_handlers_do_not_fall_back_to_raw_app_zero() {
    for forbidden in [
        "context.app_id().unwrap_or(0)",
        "context.app_id().filter(|value| *value > 0).unwrap_or(0)",
        "normalized_context_app_id(context).unwrap_or(0)",
    ] {
        assert_absent(
            "src/messaging/contacts_users_handlers.rs",
            forbidden,
            "contacts search, resolve, and top peers responses must use a normalized app scope and must not reintroduce raw app_id=0 fallback",
        );
    }
}

#[test]
fn p2p_handlers_do_not_fall_back_to_raw_app_zero() {
    for (relative_path, forbidden, reason) in [
        (
            "../mp-im/src/p2p/rpc/p2p_call_handlers.rs",
            "context.app_id().filter(|value| *value != 0).unwrap_or_else(crate::config::get_default_app_id)",
            "p2p.call handlers must use a normalized non-zero app scope for call signaling and ICE server access",
        ),
        (
            "../mp-im/src/p2p/rpc/p2p_peer_handlers.rs",
            "context.app_id().filter(|value| *value > 0).unwrap_or_else(crate::config::get_default_app_id)",
            "p2p.peer handlers must use a normalized non-zero app scope for peer registration and lookup",
        ),
        (
            "src/messaging/messages_received_queue_handler.rs",
            "context.app_id().filter(|value| *value > 0).unwrap_or_else(crate::config::get_default_app_id)",
            "messages.receivedQueue and messages.msgsAck must use a normalized non-zero app scope so QTS confirmations cannot target app_id=0",
        ),
    ] {
        assert_absent(relative_path, forbidden, reason);
        assert_absent(relative_path, ".unwrap_or(0)", reason);
    }
}

#[test]
fn repository_manager_message_writes_preserve_record_app_scope() {
    let source = production_source_before_tests("src/messaging/repository_manager.rs");
    assert!(
        source.contains("app_id: message_record.app_id"),
        "RepositoryManager::build_new_message_entity must preserve BackendMessageRecord.app_id"
    );
    assert!(
        !source.contains("app_id: 0"),
        "RepositoryManager production message writes must not hard-code app_id=0"
    );
}

#[test]
fn admin_control_handlers_use_explicit_scope_rules_instead_of_raw_app_zero() {
    let messages_source = production_source_before_tests("src/api/admin_impl/admin_messages.rs");
    for expected in [
        "if user.tenant_id != uuid::Uuid::nil()",
        "\"app_id is required for tenant scoped message search\"",
        "\"app_id is required for tenant scoped message history\"",
        "\"app_id is required for tenant scoped message delivery\"",
        "\"app_id is required for tenant scoped message moderation\"",
        "if let Some(app_id) = payload.app_id",
    ] {
        assert!(
            messages_source.contains(expected),
            "admin_messages.rs must keep explicit tenant/app scope handling and should contain `{expected}`"
        );
    }
    for forbidden in [
        "context.app_id().unwrap_or(0)",
        "normalized_context_app_id(context).unwrap_or(0)",
    ] {
        assert!(
            !messages_source.contains(forbidden),
            "admin_messages.rs must not reintroduce raw zero-app fallback `{forbidden}`"
        );
    }

    let protocol_source = production_source_before_tests("src/api/admin_impl/admin_protocol.rs");
    for expected in [
        "match (query.app_id, query.user_id)",
        "(Some(app_id), Some(user_id)) if app_id > 0 && user_id > 0",
        "(None, None) => None",
        "app_id: query.app_id",
        "user_id: query.user_id",
    ] {
        assert!(
            protocol_source.contains(expected),
            "admin_protocol.rs must keep explicit optional-scope handling and should contain `{expected}`"
        );
    }
    for forbidden in [
        "context.app_id().unwrap_or(0)",
        "normalized_context_app_id(context).unwrap_or(0)",
    ] {
        assert!(
            !protocol_source.contains(forbidden),
            "admin_protocol.rs must not reintroduce raw zero-app fallback `{forbidden}`"
        );
    }
}
