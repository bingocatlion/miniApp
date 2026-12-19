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

#[test]
fn credential_config_deserializes_values_without_printing_them() {
    let credentials = [
        ("APP__JWT__SECRET", "MP_SENTINEL_JWT_TEST"),
        (
            "APP__DATABASE__URL",
            "postgres://user:MP_SENTINEL_DB_TEST@localhost/mp",
        ),
        (
            "APP__FILESYSTEM__S3__ACCESS_KEY",
            "MP_SENTINEL_S3_ACCESS_TEST",
        ),
        (
            "APP__FILESYSTEM__S3__SECRET_KEY",
            "MP_SENTINEL_S3_SECRET_TEST",
        ),
    ];
    let env = credentials
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into();
    let config = mp_server::config::AppConfig::load_from(Path::new("nonexistent-config"), &env)
        .expect("valid credential config");
    let log = format!("{config:?}");
    assert!(
        !log.contains("MP_SENTINEL_"),
        "Debug must redact credentials"
    );
    assert!(log.matches("[REDACTED]").count() >= credentials.len());
}

/// Persisted audit entries mask credential fields and all documented token prefixes.
#[tokio::test]
async fn should_redact_credentials_when_writing_audit_records() {
    use mp_observability::{class::class_of, scrub::scrub_field};
    use mp_server::{
        audit::{AuditAction, AuditLog, AuditLogger, FileAuditLogger},
        config::FileLogConfig,
    };
    use serde_json::{json, Value};
    use uuid::Uuid;

    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("audit.jsonl");
    let logger = FileAuditLogger::new(&FileLogConfig {
        path: path.to_str().unwrap().into(),
        ..Default::default()
    })
    .await
    .unwrap();
    let prefixes = [
        "mpat_", "mprt_", "mpdv_", "mpcr_", "mpmt_", "mplt_", "mphu_", "mps_", "whsec_",
    ];
    let tokens = prefixes.map(|prefix| format!("{prefix}fixture-sentinel"));
    let host_secret = "fixture-host-key-secret";
    let signing_material = "fixture-derived-host-signing-key";
    let entry = AuditLog::new(
        Uuid::from_u128(7),
        42,
        AuditAction::Update,
        "settings".into(),
        Some("fixture-key".into()),
    )
    .with_details(json!({
        "before": {
            "Password": "fixture-password",
            "privateKey": {"data": "fixture-key-bytes"},
            "secret_ref": "kms://keys/42",
            "host_key_secret": host_secret,
            "sign_key": signing_material
        },
        "after": [
            {"tokens_seen": tokens, "note": "received mprt_fixture-sentinel from provider"},
            {"setting": "enabled", "pem": "-----BEGIN PRIVATE KEY-----\nfixture-key-material\n-----END PRIVATE KEY-----", "mpcr_fixture-sentinel": "provider label"}
        ]
    }))
    .with_error("provider rejected whsec_fixture-sentinel".into());

    // when
    logger.write(&entry).await.unwrap();
    logger.write_batch(&[entry]).await.unwrap();

    // then
    let audit_content = fs::read_to_string(&path).unwrap();
    assert!(!audit_content.contains("fixture-sentinel"));
    for secret in [
        "fixture-password",
        "fixture-key-bytes",
        "fixture-key-material",
        host_secret,
        signing_material,
    ] {
        assert!(
            !audit_content.contains(secret),
            "credential leaked to audit file"
        );
    }
    for (field, raw) in [
        ("host_key_secret", host_secret),
        ("sign_key", signing_material),
    ] {
        let (_, logged) = scrub_field(field, &json!(raw), class_of(field), b"ct-27");
        assert_eq!(
            logged, "[REDACTED]",
            "sensitive field {field} was not masked"
        );
    }
    let rows: Vec<Value> = audit_content
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["resource_id"], "fixture-key");
        assert_eq!(row["error_message"], "provider rejected [REDACTED]");
        assert_eq!(
            row["details"],
            json!({
                "before": {
                    "Password": "[REDACTED]",
                    "privateKey": "[REDACTED]",
                    "secret_ref": "kms://keys/42",
                    "host_key_secret": "[REDACTED]",
                    "sign_key": "[REDACTED]"
                },
                "after": [
                    {"tokens_seen": vec!["[REDACTED]"; 9], "note": "received [REDACTED] from provider"},
                    {"setting": "enabled", "pem": "[REDACTED]", "[REDACTED]": "provider label"}
                ]
            })
        );
    }
}
