//! Backend-generic IM/push repository contracts (ADR-0022 O-6, converged 2026-10-27).
//!
//! Each contract takes trait objects plus, where a test must force a storage-only value (for example a
//! deterministic `created_at`), a backend hook. `tests/storage_parity_contract_test.rs` runs every contract
//! with identical assertions on PostgreSQL (fresh migrated database per test) and ScyllaDB (fresh keyspace
//! per test). The assertions are the union (stronger variant) of the former per-backend suites:
//! `message_repository_{postgres,scylla}_contract_test`, `moderation_report_outbox_{postgres,scylla}_contract_test` and the generic part of
//! `device_token_endpoint_repository_scylla_contract_test`.

#![allow(dead_code)]

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use futures_util::future::BoxFuture;
use mp_server::repository::{
    DeviceTokenEndpointKey, DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository,
    DeviceTokenOwnerRelation, MessageRepository, ModerationReportOutboxRepository,
    ModerationReportOutboxStatus, NewMessageEntity, NewReportEntity, RegisterDeviceTokenEndpoint,
};
use std::collections::BTreeSet;
use std::time::Duration;
use uuid::Uuid;

/// Backend hook that overwrites the stored `created_at` of one protocol message.
pub type SetMessageCreatedAt<'a> =
    &'a (dyn Fn(Uuid, DateTime<Utc>) -> BoxFuture<'static, ()> + Sync);

/// Positive app id that does not collide across runs on one store.
fn unique_app_id() -> i64 {
    800_000_000 + (Uuid::new_v4().as_u128() % 100_000_000) as i64
}

fn chat_message(
    app_id: i64,
    target_id: i64,
    protocol_message_id: i32,
    content: &str,
) -> NewMessageEntity {
    let mut message = NewMessageEntity::new(
        app_id,
        9100 + app_id,
        "text".to_string(),
        "chat".to_string(),
        content.to_string(),
    );
    message.target_id = Some(target_id.to_string());
    message.protocol_message_id = Some(protocol_message_id);
    message
}

/// MessageRepository: the latest-by-target query is app scoped and newest first.
pub async fn message_latest_target_query_is_app_scoped_contract(
    repo: &dyn MessageRepository,
    set_created_at: SetMessageCreatedAt<'_>,
) {
    let app_one = unique_app_id();
    let app_two = app_one + 1;
    let chat_id = unique_app_id();

    let app_one_first = repo
        .create(chat_message(app_one, chat_id, 3101, "parity-app-one-first"))
        .await
        .expect("insert app one first message");
    let app_two_newer = repo
        .create(chat_message(app_two, chat_id, 4201, "parity-app-two-newer"))
        .await
        .expect("insert app two newer message");
    let app_one_second = repo
        .create(chat_message(
            app_one,
            chat_id,
            3102,
            "parity-app-one-second",
        ))
        .await
        .expect("insert app one second message");

    set_created_at(app_one_first.id, "2026-07-04T00:00:01Z".parse().unwrap()).await;
    set_created_at(app_two_newer.id, "2026-07-04T00:00:03Z".parse().unwrap()).await;
    set_created_at(app_one_second.id, "2026-07-04T00:00:02Z".parse().unwrap()).await;

    let latest = repo
        .find_latest_by_target_for_app(app_one, "chat", &chat_id.to_string(), 2)
        .await
        .expect("query latest app one messages");
    assert_eq!(
        latest
            .iter()
            .map(|message| message.app_id)
            .collect::<Vec<_>>(),
        vec![app_one, app_one],
        "latest target query must not include messages from another app"
    );
    assert_eq!(
        latest
            .iter()
            .map(|message| message.protocol_message_id)
            .collect::<Vec<_>>(),
        vec![Some(3102), Some(3101)],
        "app-scoped latest target query keeps app-local newest-first ordering"
    );
}

fn report(tenant_id: Uuid, app_id: i64) -> NewReportEntity {
    NewReportEntity {
        tenant_id,
        app_id,
        reporter_user_id: Some(42),
        idempotency_key: "a".repeat(64),
        target_type: "user".to_string(),
        target_id: Some("99".to_string()),
        reason: Some("spam".to_string()),
        details: Some(serde_json::json!({ "source": "parity-outbox-contract" })),
    }
}

/// ModerationReportOutboxRepository: report + intent are atomic, idempotent per app, and the lease is fenced.
/// Needs a store whose global due queue holds no other test's intents (fresh database / keyspace).
pub async fn moderation_report_outbox_is_atomic_idempotent_and_lease_safe_contract(
    repository: &dyn ModerationReportOutboxRepository,
) {
    let tenant_id = Uuid::new_v4();
    let app_id = unique_app_id();

    let (first, first_created) = repository
        .create_report_with_outbox(report(tenant_id, app_id))
        .await
        .expect("create report and intent atomically");
    let (replayed, replay_created) = repository
        .create_report_with_outbox(report(tenant_id, app_id))
        .await
        .expect("replay returns original report");
    let (other_app, other_app_created) = repository
        .create_report_with_outbox(report(tenant_id, app_id + 1))
        .await
        .expect("same idempotency key remains app scoped");
    assert!(first_created);
    assert!(!replay_created);
    assert_eq!(first.id, replayed.id);
    assert!(other_app_created);
    assert_ne!(first.id, other_app.id);

    let events = repository
        .list_by_report(tenant_id, app_id, first.id)
        .await
        .expect("load one durable intent");
    assert_eq!(events.len(), 1);

    let now = Utc::now();
    let leased = repository
        .claim_due("parity-contract-a", now, Duration::from_millis(1), 10)
        .await
        .expect("claim due report intent")
        .into_iter()
        .find(|event| event.app_id == app_id && event.report_id == first.id)
        .expect("contract intent appears in the due queue");
    let stale_token = leased.lease_token.expect("lease token");
    repository
        .mark_delivery_failed(
            app_id,
            leased.event_id,
            "parity-contract-a",
            &stale_token.to_string(),
            "broker unavailable",
            now,
        )
        .await
        .expect("failed publish retains retryable intent");

    let retried = repository
        .claim_due(
            "parity-contract-b",
            now + ChronoDuration::seconds(1),
            Duration::from_secs(30),
            10,
        )
        .await
        .expect("claim retried intent")
        .into_iter()
        .find(|event| event.app_id == app_id && event.report_id == first.id)
        .expect("failed intent is retried");
    let current_token = retried.lease_token.expect("retry lease token");
    assert_ne!(stale_token, current_token);
    assert!(repository
        .mark_delivered(
            app_id,
            retried.event_id,
            "parity-contract-a",
            &stale_token.to_string()
        )
        .await
        .is_err());
    repository
        .mark_delivered(
            app_id,
            retried.event_id,
            "parity-contract-b",
            &current_token.to_string(),
        )
        .await
        .expect("current lease token acknowledges delivery");

    let persisted = repository
        .list_by_report(tenant_id, app_id, first.id)
        .await
        .expect("load delivered intent");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].status, ModerationReportOutboxStatus::Delivered);
    assert_eq!(persisted[0].retry_count, 1);
}

/// DeviceTokenEndpointRepository: `list_for_owner` returns only endpoints of the exact owner scope.
pub async fn endpoint_lists_only_endpoints_for_an_exact_owner_scope_contract(
    repository: &dyn DeviceTokenEndpointRepository,
) {
    let tenant_id = Uuid::new_v4();
    let owner = DeviceTokenOwnerRelation {
        user_id: 41,
        device_id: 51,
    };
    let other_owner = DeviceTokenOwnerRelation {
        user_id: 42,
        device_id: 51,
    };
    let matching_key = DeviceTokenEndpointKey {
        tenant_id,
        app_id: 29,
        token_type: 1,
        app_sandbox: false,
        token_hash: format!("parity-owner-lookup-{}", Uuid::new_v4()),
    };
    let other_key = DeviceTokenEndpointKey {
        token_hash: format!("parity-owner-lookup-other-{}", Uuid::new_v4()),
        ..matching_key.clone()
    };
    for (key, caller, token) in [
        (matching_key.clone(), owner, vec![1, 2, 3]),
        (other_key, other_owner, vec![4, 5, 6]),
    ] {
        repository
            .register(RegisterDeviceTokenEndpoint {
                key,
                encrypted_token: token,
                token_key_version: 7,
                encrypted_secret: Some(vec![4, 5, 6]),
                secret_key_version: Some(8),
                no_muted: false,
                caller,
                owner_snapshot: BTreeSet::from([caller]),
                expected_version: None,
            })
            .await
            .expect("register endpoint fixture");
    }

    let endpoints = repository
        .list_for_owner(&DeviceTokenEndpointOwnerScope {
            tenant_id,
            app_id: 29,
            owner,
        })
        .await
        .expect("resolve exact owner scope");
    assert_eq!(endpoints.len(), 1);
    assert_eq!(endpoints[0].key, matching_key);
    assert!(repository
        .list_for_owner(&DeviceTokenEndpointOwnerScope {
            tenant_id: Uuid::new_v4(),
            app_id: 29,
            owner,
        })
        .await
        .expect("resolve other-tenant owner scope")
        .is_empty());
}
