use std::fs;
use std::path::Path;

fn backend_source(relative_path: &str) -> String {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let path = Path::new(manifest_dir).join(relative_path);
    fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

#[test]
fn push_provider_logs_do_not_include_device_token_prefixes() {
    for relative_path in ["src/updates/push/apns.rs", "src/updates/push/fcm.rs"] {
        let source = backend_source(relative_path);
        assert!(
            !source.contains("masked_token = &device_token"),
            "{relative_path} must not derive log fields from raw device token prefixes"
        );
        assert!(
            !source.contains("token={}..."),
            "{relative_path} must not log raw token prefixes"
        );
    }
}

#[test]
fn im_trace_log_events_do_not_export_identity_or_message_identifiers() {
    let registry = backend_source("src/messaging/gateway/method_registry.rs");
    for forbidden in [
        "request_id={}",
        "user_id={:?}",
        "device_id={}",
        "session_id={}",
    ] {
        assert!(
            !registry.contains(forbidden),
            "RPC dispatch logs must not export {forbidden}"
        );
    }

    let audit = backend_source("src/messaging/gateway/audit.rs");
    for forbidden in ["user_id = ?event.user_id", "peer_id = ?event.peer_id"] {
        assert!(
            !audit.contains(forbidden),
            "tracing audit events must not export {forbidden}"
        );
    }

    let message_ops = backend_source("src/messaging/message_ops_handlers.rs");
    let dialog_log_scope = message_ops
        .split("fn upsert_dialog_snapshot_data")
        .nth(1)
        .and_then(|source| source.split("fn update_dialog_read_history_state").next())
        .expect("dialog snapshot helper should exist");
    for forbidden in [
        "app_id = dialog.app_id",
        "owner_user_id = owner_user_id.unwrap_or(0)",
        "peer_id,",
        "top_message = dialog.top_message",
        "pts = dialog.pts",
    ] {
        assert!(
            !dialog_log_scope.contains(forbidden),
            "dialog trace events must not export {forbidden}"
        );
    }

    let consumer = backend_source("src/updates/event_bus/consumer.rs");
    let push_log_scope = consumer
        .split("fn handle_push_notification_with_parent")
        .nth(1)
        .and_then(|source| source.split("fn try_external_push").next())
        .expect("push notification handler should exist");
    for forbidden in [
        "app_id={}",
        "user_id={}",
        "device_ids={:?}",
        "update_kind={}",
        "reason={}",
        "format!(\"{kind:?}\")",
    ] {
        assert!(
            !push_log_scope.contains(forbidden),
            "push trace log events must not export {forbidden}"
        );
    }
}
