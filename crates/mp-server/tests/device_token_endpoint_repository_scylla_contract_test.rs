#![cfg(feature = "scylla-backend")]

use chrono::{Duration as ChronoDuration, Utc};
use mp_im::push::{
    endpoint_contract::EndpointStoreError, endpoint_outbox::DeviceTokenOutboxStore,
    scylla_endpoints::ScyllaDeviceTokenEndpoints,
};
use mp_server::repository::scylla_impl::ScyllaDeviceTokenEndpointRepository;
use mp_server::repository::{
    DeviceTokenEndpointKey, DeviceTokenEndpointKeyVersionScope, DeviceTokenEndpointOutboxKind,
    DeviceTokenEndpointOutboxStatus, DeviceTokenEndpointRepository, DeviceTokenOwnerRelation,
    ReencryptDeviceTokenEndpoint, RegisterDeviceTokenEndpoint, RepositoryError,
};
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use std::collections::BTreeSet;
use std::env;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

const RESTART_SEED_TENANT_ENV: &str = "DEVICE_TOKEN_ENDPOINT_SCYLLA_RESTART_SEED_TENANT";

fn scylla_timestamp(now: chrono::DateTime<Utc>) -> chrono::DateTime<Utc> {
    chrono::DateTime::<Utc>::from_timestamp_millis(now.timestamp_millis())
        .expect("millisecond precision timestamp")
}

async fn scylla_session() -> Arc<Session> {
    let points = env::var("SCYLLA_CONTACT_POINTS")
        .expect("Scylla endpoint contract requires SCYLLA_CONTACT_POINTS");
    let keyspace =
        env::var("SCYLLA_KEYSPACE").expect("Scylla endpoint contract requires SCYLLA_KEYSPACE");
    Arc::new(
        SessionBuilder::new()
            .known_nodes(&points.split(',').collect::<Vec<_>>())
            .use_keyspace(&keyspace, true)
            .build()
            .await
            .expect("Scylla endpoint contract requires a live preprovisioned keyspace"),
    )
}

async fn scylla_live_session_without_keyspace() -> Arc<Session> {
    let points = env::var("SCYLLA_CONTACT_POINTS")
        .expect("Scylla endpoint contract requires SCYLLA_CONTACT_POINTS");
    Arc::new(
        SessionBuilder::new()
            .known_nodes(&points.split(',').collect::<Vec<_>>())
            .build()
            .await
            .expect("Scylla endpoint contract requires a live session"),
    )
}

fn request(
    key: DeviceTokenEndpointKey,
    caller: DeviceTokenOwnerRelation,
    owners: &[DeviceTokenOwnerRelation],
    token: &[u8],
    expected_version: Option<u64>,
) -> RegisterDeviceTokenEndpoint {
    RegisterDeviceTokenEndpoint {
        key,
        encrypted_token: token.to_vec(),
        token_key_version: 7,
        encrypted_secret: Some(vec![4, 5, 6]),
        secret_key_version: Some(8),
        no_muted: false,
        caller,
        owner_snapshot: owners.iter().copied().collect::<BTreeSet<_>>(),
        expected_version,
    }
}

#[tokio::test]
async fn scylla_empty_key_version_proof_rejects_invalid_scope_before_schema_access() {
    let repository =
        ScyllaDeviceTokenEndpointRepository::new(scylla_live_session_without_keyspace().await);
    let invalid_scope = DeviceTokenEndpointKeyVersionScope {
        tenant_id: Uuid::nil(),
        app_id: 93,
        key_version: 7,
    };

    assert!(matches!(
        repository
            .record_empty_key_version_proof(&invalid_scope, Utc::now())
            .await,
        Err(RepositoryError::Validation(message)) if message == "tenant_id must not be nil"
    ));
}

#[tokio::test]
async fn scylla_empty_key_version_proof_is_durable_and_fail_closed() {
    // given
    let repository = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
    let caller = DeviceTokenOwnerRelation {
        user_id: 94_001,
        device_id: 94_002,
    };
    let key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: 94_003,
        token_type: 1,
        app_sandbox: false,
        token_hash: format!("scylla-retirement-audit-{}", Uuid::new_v4()),
    };
    let scope = DeviceTokenEndpointKeyVersionScope {
        tenant_id: key.tenant_id,
        app_id: key.app_id,
        key_version: 7,
    };
    let freeze_started_at = Utc::now();
    let expected_freeze_started_at = scylla_timestamp(freeze_started_at);
    repository
        .register(request(key.clone(), caller, &[caller], &[1, 2, 3], None))
        .await
        .expect("seed endpoint reference");
    let freeze = repository
        .acquire_key_retirement_freeze(&scope, "scylla-audit-node", freeze_started_at)
        .await
        .expect("acquire freeze before proof");
    assert_eq!(freeze.started_at, expected_freeze_started_at);

    // when
    let proof_started_at = Utc::now();
    let referenced = repository
        .record_empty_key_version_proof(&scope, proof_started_at)
        .await;
    repository
        .unregister(&key, caller, BTreeSet::from([caller]), Some(1))
        .await
        .expect("remove final endpoint owner");
    let audit_started_at = Utc::now();
    let expected_audit_started_at = scylla_timestamp(audit_started_at);
    let audit = repository
        .record_empty_key_version_proof(&scope, audit_started_at)
        .await
        .expect("persist empty reference proof");
    let audits = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await)
        .list_key_retirement_audits(&scope)
        .await
        .expect("read durable retirement audit");
    repository
        .release_key_retirement_freeze(&freeze)
        .await
        .expect("release audit freeze");

    // then
    assert!(matches!(
        referenced,
        Err(RepositoryError::Validation(message))
            if message == "device-token key version still has endpoint references"
    ));
    assert_eq!(audit.scope, scope);
    assert_eq!(audit.reference_count, 0);
    assert_eq!(audit.created_at, expected_audit_started_at);
    assert_eq!(audit.created_at.timestamp_subsec_micros() % 1_000, 0);
    assert_eq!(freeze.started_at, expected_freeze_started_at);
    assert_eq!(audits, vec![audit]);
}

#[tokio::test]
async fn scylla_writer_freeze_blocks_new_references_and_fences_stale_release() {
    let repository = Arc::new(ScyllaDeviceTokenEndpointRepository::new(
        scylla_session().await,
    ));
    let key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: 94_004,
        token_type: 1,
        app_sandbox: false,
        token_hash: format!("scylla-retirement-freeze-{}", Uuid::new_v4()),
    };
    let scope = DeviceTokenEndpointKeyVersionScope {
        tenant_id: key.tenant_id,
        app_id: key.app_id,
        key_version: 7,
    };
    let owner = DeviceTokenOwnerRelation {
        user_id: 94_401,
        device_id: 94_501,
    };
    let first = repository
        .acquire_key_retirement_freeze(&scope, "scylla-freeze-a", Utc::now())
        .await
        .expect("first Scylla writer freeze");
    assert_eq!(first.generation, 1);
    assert_eq!(first.started_at.timestamp_subsec_micros() % 1_000, 0);

    let blocked = repository
        .register(request(key.clone(), owner, &[owner], &[1, 2, 3], None))
        .await
        .expect_err("active freeze must reject new key references");
    assert!(
        matches!(
            &blocked,
            RepositoryError::Validation(message)
                if message == "device-token key version is frozen for new writers"
        ),
        "blocked={blocked:?}"
    );

    let replacement = repository
        .acquire_key_retirement_freeze(&scope, "scylla-freeze-b", Utc::now())
        .await
        .expect("replacement Scylla writer freeze");
    assert_eq!(replacement.generation, 2);
    assert!(!repository
        .release_key_retirement_freeze(&first)
        .await
        .expect("stale freeze release should be fenced"));
    assert!(repository
        .release_key_retirement_freeze(&replacement)
        .await
        .expect("current freeze release"));

    let created = repository
        .register(request(key.clone(), owner, &[owner], &[1, 2, 3], None))
        .await
        .expect("registration after freeze release");
    let reencrypt_scope = DeviceTokenEndpointKeyVersionScope {
        key_version: 9,
        ..scope
    };
    let second_freeze = repository
        .acquire_key_retirement_freeze(&reencrypt_scope, "scylla-freeze-c", Utc::now())
        .await
        .expect("second active freeze");
    let reencrypt = repository
        .reencrypt(ReencryptDeviceTokenEndpoint {
            key: key.clone(),
            expected_version: created.version,
            expected_token_key_version: 7,
            expected_secret_key_version: Some(8),
            encrypted_token: b"new-token-envelope".to_vec(),
            token_key_version: 9,
            encrypted_secret: Some(b"new-secret-envelope".to_vec()),
            secret_key_version: Some(10),
        })
        .await
        .expect_err("active freeze must reject re-encryption to a new key");
    assert!(
        matches!(
            &reencrypt,
            RepositoryError::Validation(message)
                if message == "device-token key version is frozen for new writers"
        ),
        "reencrypt={reencrypt:?}"
    );

    assert!(repository
        .unregister(&key, owner, BTreeSet::from([owner]), Some(created.version))
        .await
        .expect("unregister must drain existing reference during freeze"));
    let audit = repository
        .record_empty_key_version_proof(&reencrypt_scope, Utc::now())
        .await
        .expect("proof while freeze remains active");
    assert_eq!(audit.reference_count, 0);
    assert!(repository
        .release_key_retirement_freeze(&second_freeze)
        .await
        .expect("release second freeze"));
}

#[tokio::test]
async fn scylla_freeze_rejects_a_pending_writer_intent() {
    // given
    let repository = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
    let scope = DeviceTokenEndpointKeyVersionScope {
        tenant_id: Uuid::new_v4(),
        app_id: 94_005,
        key_version: 11,
    };
    repository
        .find(&DeviceTokenEndpointKey {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            token_type: 1,
            app_sandbox: false,
            token_hash: format!("scylla-pending-intent-{}", Uuid::new_v4()),
        })
        .await
        .expect("initialize endpoint schema");
    scylla_session()
        .await
        .query_unpaged(
            "INSERT INTO device_token_key_retirement_freeze \
             (tenant_id, app_id, key_version, generation, owner, started_at, active, pending_mutation_ids) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            (
                scope.tenant_id,
                scope.app_id,
                i64::from(scope.key_version),
                0_i64,
                "",
                Utc::now(),
                false,
                BTreeSet::from([Uuid::new_v4()]),
            ),
        )
        .await
        .expect("seed pending writer intent");

    // when
    let result = repository
        .acquire_key_retirement_freeze(&scope, "scylla-freeze-pending", Utc::now())
        .await;

    // then
    assert!(matches!(
        result,
        Err(RepositoryError::Validation(message))
            if message == "device-token key retirement writer intent is pending"
    ));
}

#[tokio::test]
async fn scylla_secret_scope_freeze_rejects_dual_material_registration() {
    // given
    let repository = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
    let key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: 94_006,
        token_type: 1,
        app_sandbox: false,
        token_hash: format!("scylla-secret-freeze-{}", Uuid::new_v4()),
    };
    let owner = DeviceTokenOwnerRelation {
        user_id: 94_601,
        device_id: 94_701,
    };
    let secret_scope = DeviceTokenEndpointKeyVersionScope {
        tenant_id: key.tenant_id,
        app_id: key.app_id,
        key_version: 8,
    };
    let freeze = repository
        .acquire_key_retirement_freeze(&secret_scope, "scylla-secret-freeze", Utc::now())
        .await
        .expect("freeze secret key version");

    // when
    let result = repository
        .register(request(key, owner, &[owner], &[7, 8, 9], None))
        .await;

    // then
    assert!(
        matches!(
            &result,
            Err(RepositoryError::Validation(message))
                if message == "device-token key version is frozen for new writers"
        ),
        "result={result:?}"
    );
    assert!(repository
        .release_key_retirement_freeze(&freeze)
        .await
        .expect("release secret freeze"));
}

#[tokio::test]
async fn scylla_endpoint_repository_is_atomic_tenant_scoped_and_restart_safe() {
    if let Some(value) = env::var_os(RESTART_SEED_TENANT_ENV) {
        let tenant_id =
            Uuid::parse_str(&value.to_string_lossy()).expect("restart seed tenant UUID");
        let repository = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
        let caller = DeviceTokenOwnerRelation {
            user_id: 31,
            device_id: 41,
        };
        repository
            .register(request(
                DeviceTokenEndpointKey {
                    tenant_id,
                    app_id: 19,
                    token_type: 2,
                    app_sandbox: false,
                    token_hash: "scylla-endpoint-restart".into(),
                },
                caller,
                &[caller],
                &[7, 7, 7],
                None,
            ))
            .await
            .expect("seed endpoint before process restart");
        return;
    }

    let restart_tenant_id = Uuid::new_v4();
    {
        let status = Command::new(env::current_exe().expect("current test executable"))
            .arg("scylla_endpoint_repository_is_atomic_tenant_scoped_and_restart_safe")
            .arg("--exact")
            .arg("--nocapture")
            .arg("--test-threads=1")
            .env(RESTART_SEED_TENANT_ENV, restart_tenant_id.to_string())
            .status()
            .expect("run Scylla endpoint seed process");
        assert!(
            status.success(),
            "Scylla endpoint seed process failed: {status}"
        );

        let repository = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
        let key = DeviceTokenEndpointKey {
            tenant_id: restart_tenant_id,
            app_id: 19,
            token_type: 2,
            app_sandbox: false,
            token_hash: "scylla-endpoint-restart".into(),
        };
        let endpoint = repository
            .find(&key)
            .await
            .expect("read endpoint after process restart")
            .expect("endpoint must survive process restart");
        assert_eq!(endpoint.encrypted_token, vec![7, 7, 7]);
    }

    let repository = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
    let caller = DeviceTokenOwnerRelation {
        user_id: 11,
        device_id: 21,
    };
    let other_owner = DeviceTokenOwnerRelation {
        user_id: 12,
        device_id: 21,
    };
    let replacement_owner = DeviceTokenOwnerRelation {
        user_id: 13,
        device_id: 21,
    };
    let key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: 7,
        token_type: 1,
        app_sandbox: false,
        token_hash: format!("scylla-endpoint-{}", Uuid::new_v4()),
    };
    let other_tenant_key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        ..key.clone()
    };

    let first = repository
        .register(request(
            key.clone(),
            caller,
            &[caller, other_owner],
            &[1, 2, 3],
            None,
        ))
        .await
        .expect("first endpoint registration");
    assert_eq!(first.version, 1);
    let idempotent = repository
        .register(request(
            key.clone(),
            caller,
            &[caller, other_owner],
            &[1, 2, 3],
            Some(1),
        ))
        .await
        .expect("idempotent registration");
    assert_eq!(idempotent.version, 1);

    let replacement = repository
        .register(request(
            key.clone(),
            caller,
            &[caller, replacement_owner],
            &[9, 8, 7],
            Some(1),
        ))
        .await
        .expect("owner replacement");
    assert_eq!(replacement.version, 2);
    assert!(repository
        .register(request(key.clone(), caller, &[caller], &[0], Some(1)))
        .await
        .is_err());

    assert!(repository
        .unregister(
            &key,
            caller,
            [caller, other_owner].into_iter().collect(),
            Some(2),
        )
        .await
        .is_err());
    assert!(repository
        .unregister(
            &key,
            caller,
            [caller, replacement_owner].into_iter().collect(),
            Some(2),
        )
        .await
        .expect("caller-only unregister"));
    assert_eq!(
        repository.find(&key).await.unwrap().unwrap().owner_snapshot,
        [replacement_owner].into_iter().collect()
    );

    repository
        .register(request(
            other_tenant_key.clone(),
            caller,
            &[caller],
            &[3, 3, 3],
            None,
        ))
        .await
        .expect("other tenant endpoint registration");
    assert!(repository.find(&other_tenant_key).await.unwrap().is_some());

    assert!(repository
        .unregister(
            &key,
            replacement_owner,
            [replacement_owner].into_iter().collect(),
            Some(3),
        )
        .await
        .expect("final endpoint unregister"));
    assert!(repository.find(&key).await.unwrap().is_none());
    let events = repository.list_outbox(&key).await.unwrap();
    for event in &events {
        assert_eq!(event.next_attempt_at.timestamp_subsec_micros() % 1_000, 0);
    }
    assert_eq!(
        events[0].next_attempt_at.timestamp_subsec_micros() % 1_000,
        0
    );
    let kinds: Vec<_> = events.into_iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        vec![
            DeviceTokenEndpointOutboxKind::Registered,
            DeviceTokenEndpointOutboxKind::OwnerSetReplaced,
            DeviceTokenEndpointOutboxKind::OwnerRemoved,
            DeviceTokenEndpointOutboxKind::EndpointRemoved,
        ]
    );
}

/// Reconstructs a historical token partition that predates retirement records.
async fn delete_retirement_record(session: &Session, key: &DeviceTokenEndpointKey) {
    session
        .query_unpaged(
            "DELETE FROM device_token_endpoint_aggregate \
             WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? \
             AND token_hash = ? AND row_kind = 'retirement' AND row_id = ?",
            (
                key.tenant_id,
                key.app_id,
                key.token_type,
                key.app_sandbox,
                key.token_hash.as_str(),
                Uuid::nil(),
            ),
        )
        .await
        .unwrap();
}

#[rstest::rstest]
#[case::retirement_row(false, false)]
#[case::legacy_outbox(true, false)]
#[case::legacy_live_endpoint(false, true)]
#[tokio::test]
async fn scylla_recreated_endpoint_rejects_an_unbind_from_its_retired_generation(
    #[case] legacy_removal: bool,
    #[case] legacy_reissued: bool,
) {
    let session = scylla_session().await;
    let repository = ScyllaDeviceTokenEndpointRepository::new(session.clone());
    let owner = DeviceTokenOwnerRelation {
        user_id: 11,
        device_id: 21,
    };
    let owners = BTreeSet::from([owner]);
    let key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: 7,
        token_type: 2,
        app_sandbox: false,
        token_hash: "scylla-reissued-token".into(),
    };
    let first = repository
        .register(request(key.clone(), owner, &[owner], &[1], None))
        .await
        .unwrap();
    if legacy_reissued {
        // Older writers could leave a live version 1 after publishing a higher version.
        let event = repository.list_outbox(&key).await.unwrap().remove(0);
        session
            .query_unpaged(
                "UPDATE device_token_endpoint_aggregate SET event_version = 6 \
                 WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? \
                 AND token_hash = ? AND row_kind = 'outbox' AND row_id = ?",
                (
                    key.tenant_id,
                    key.app_id,
                    key.token_type,
                    key.app_sandbox,
                    key.token_hash.as_str(),
                    event.event_id,
                ),
            )
            .await
            .unwrap();
        delete_retirement_record(&session, &key).await;
    }
    assert!(repository
        .unregister(&key, owner, owners.clone(), Some(first.version))
        .await
        .unwrap());
    assert!(repository.find(&key).await.unwrap().is_none());
    if legacy_removal {
        // Reproduce a historical physical deletion that retained only its outbox event.
        delete_retirement_record(&session, &key).await;
    }

    // Reopen through a fresh connection before the host re-registers the same token.
    let reopened = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
    let current = reopened
        .register(request(key.clone(), owner, &[owner], &[2], None))
        .await
        .unwrap();
    assert!(matches!(
        repository
            .unregister(&key, owner, owners, Some(first.version))
            .await,
        Err(RepositoryError::Validation(message)) if message == "endpoint version conflict"
    ));
    assert_eq!(reopened.find(&key).await.unwrap(), Some(current));
    let events = reopened.list_outbox(&key).await.unwrap();
    assert_eq!(
        events.iter().map(|event| event.version).collect::<Vec<_>>(),
        if legacy_reissued {
            [6, 7, 8]
        } else {
            [1, 2, 3]
        }
    );
}

#[tokio::test]
async fn scylla_device_rotation_replaces_legacy_owners_without_removing_another_device() {
    use mp_server::repository::DeviceTokenEndpointOwnerScope;

    let repository = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
    let caller = DeviceTokenOwnerRelation {
        user_id: 11,
        device_id: 21,
    };
    let prior_account = DeviceTokenOwnerRelation {
        user_id: 12,
        device_id: 21,
    };
    let sibling = DeviceTokenOwnerRelation {
        user_id: 13,
        device_id: 22,
    };
    let old = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: 7,
        token_type: 2,
        app_sandbox: false,
        token_hash: "scylla-previous-token".into(),
    };
    let new = DeviceTokenEndpointKey {
        token_hash: "scylla-current-token".into(),
        ..old.clone()
    };
    repository
        .register(request(
            old.clone(),
            caller,
            &[caller, prior_account, sibling],
            &[1],
            None,
        ))
        .await
        .unwrap();
    let prior_only = DeviceTokenEndpointKey {
        token_hash: "scylla-prior-account-only".into(),
        ..old.clone()
    };
    repository
        .register(request(
            prior_only.clone(),
            prior_account,
            &[prior_account],
            &[3],
            None,
        ))
        .await
        .unwrap();
    let current = repository
        .register_for_device(request(new, caller, &[caller], &[2], None))
        .await
        .unwrap();
    let scope = |owner| DeviceTokenEndpointOwnerScope {
        tenant_id: old.tenant_id,
        app_id: old.app_id,
        owner,
    };
    let reopened = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
    assert_eq!(
        reopened.list_for_owner(&scope(caller)).await.unwrap(),
        [current.clone()]
    );
    assert!(reopened
        .list_for_owner(&scope(prior_account))
        .await
        .unwrap()
        .is_empty());
    assert!(reopened.find(&prior_only).await.unwrap().is_none());
    let retired = reopened.list_outbox(&prior_only).await.unwrap();
    assert_eq!(retired.len(), 2);
    assert_eq!(
        retired[1].kind,
        DeviceTokenEndpointOutboxKind::EndpointRemoved
    );
    let old = reopened.find(&old).await.unwrap().unwrap();
    assert_eq!(old.owner_snapshot, BTreeSet::from([sibling]));
    assert_eq!(
        reopened.list_for_owner(&scope(sibling)).await.unwrap(),
        [old.clone()]
    );
    let events = reopened.list_outbox(&old.key).await.unwrap();
    assert_eq!(
        events.last().unwrap().kind,
        DeviceTokenEndpointOutboxKind::OwnerRemoved
    );
    assert_eq!(events.last().unwrap().version, old.version);

    // Recreate the retired aggregate through the legacy path to model an uncleaned lookup.
    reopened
        .register(request(prior_only, caller, &[caller], &[3], None))
        .await
        .unwrap();
    assert_eq!(
        reopened.list_for_owner(&scope(caller)).await.unwrap(),
        [current]
    );
}

/// Replays the database state left when the retirement LWT commits before its lookup cleanup.
#[rstest::rstest]
#[case::recorded_versions(false, false, false)]
#[case::legacy_event_and_lookup(true, false, false)]
#[case::newer_live_reference(false, true, false)]
#[case::legacy_reissue(true, true, false)]
#[case::legacy_clock_skew(true, false, true)]
#[tokio::test]
async fn scylla_device_rotation_repairs_interrupted_key_version_cleanup(
    #[case] legacy: bool,
    #[case] reissue: bool,
    #[case] skewed_timestamp: bool,
) {
    let session = scylla_session().await;
    let repository = ScyllaDeviceTokenEndpointRepository::new(session.clone());
    let owner = DeviceTokenOwnerRelation {
        user_id: 51,
        device_id: 61,
    };
    let old = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: 17,
        token_type: 2,
        app_sandbox: false,
        token_hash: "scylla-interrupted-old".into(),
    };
    let new = DeviceTokenEndpointKey {
        token_hash: "scylla-interrupted-new".into(),
        ..old.clone()
    };
    let mut original = request(old.clone(), owner, &[owner], &[1], None);
    if skewed_timestamp {
        original.token_key_version = 13;
        original.secret_key_version = Some(14);
    }
    let original = repository.register_for_device(original).await.unwrap();
    if skewed_timestamp {
        repository
            .reencrypt(ReencryptDeviceTokenEndpoint {
                key: old.clone(),
                expected_version: original.version,
                expected_token_key_version: 13,
                expected_secret_key_version: Some(14),
                encrypted_token: vec![15],
                token_key_version: 7,
                encrypted_secret: Some(vec![16]),
                secret_key_version: Some(8),
            })
            .await
            .unwrap();
        let creation = repository.list_outbox(&old).await.unwrap().remove(0);
        let future = scylla_timestamp(Utc::now() + ChronoDuration::hours(1));
        session.query_unpaged(
            "UPDATE device_token_endpoint_aggregate SET event_created_at = ? \
             WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? \
             AND row_kind = 'outbox' AND row_id = ?",
            (future, old.tenant_id, old.app_id, old.token_type, old.app_sandbox, old.token_hash.as_str(), creation.event_id),
        ).await.unwrap();
    }
    let mut index_rows = Vec::new();
    for (key_version, kind) in [(7_i64, "token"), (8_i64, "secret")] {
        let (row,) = session
            .query_unpaged(
                "SELECT JSON * FROM device_token_endpoint_key_version_lookup \
                 WHERE tenant_id = ? AND app_id = ? AND key_version = ? AND material_kind = ? \
                 AND token_type = ? AND app_sandbox = ? AND token_hash = ?",
                (
                    old.tenant_id,
                    old.app_id,
                    key_version,
                    kind,
                    old.token_type,
                    old.app_sandbox,
                    old.token_hash.as_str(),
                ),
            )
            .await
            .unwrap()
            .into_rows_result()
            .unwrap()
            .first_row::<(String,)>()
            .unwrap();
        let row = if legacy {
            let mut legacy_row: serde_json::Value = serde_json::from_str(&row).unwrap();
            legacy_row
                .as_object_mut()
                .unwrap()
                .remove("endpoint_version");
            legacy_row.to_string()
        } else {
            row
        };
        index_rows.push(row);
    }
    let mut replacement = request(new.clone(), owner, &[owner], &[2], None);
    replacement.token_key_version = 9;
    replacement.secret_key_version = Some(10);
    let current = repository
        .register_for_device(replacement.clone())
        .await
        .unwrap();
    let removed = repository
        .list_outbox(&old)
        .await
        .unwrap()
        .into_iter()
        .find(|event| event.kind == DeviceTokenEndpointOutboxKind::EndpointRemoved)
        .unwrap();
    assert!(repository.find(&old).await.unwrap().is_none());

    // Restore only writes that would still be pending after the aggregate commit.
    for row in index_rows {
        session
            .query_unpaged(
                "INSERT INTO device_token_endpoint_key_version_lookup JSON ?",
                (row,),
            )
            .await
            .unwrap();
    }
    if legacy {
        session
            .query_unpaged(
                "DELETE token_key_version, secret_key_version FROM device_token_endpoint_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? \
                 AND row_kind = 'outbox' AND row_id = ?",
                (old.tenant_id, old.app_id, old.token_type, old.app_sandbox, old.token_hash.as_str(), removed.event_id),
            )
            .await
            .unwrap();
    }
    let state = bincode::serialize(&(
        Some(&new.token_hash),
        Option::<()>::None,
        vec![(&old.token_hash, removed.event_id)],
    ))
    .unwrap();
    session
        .query_unpaged(
            "UPDATE device_token_endpoint_device_slot SET revision = ?, state = ? \
             WHERE tenant_id = ? AND app_id = ? AND device_id = ? AND token_type = ? AND app_sandbox = ?",
            (Uuid::new_v4(), state, old.tenant_id, old.app_id, owner.device_id, old.token_type, old.app_sandbox),
        )
        .await
        .unwrap();

    let mut live = None;
    if reissue {
        let sibling = DeviceTokenOwnerRelation {
            user_id: 52,
            device_id: 62,
        };
        let reissued = repository
            .register_for_device(request(old.clone(), sibling, &[sibling], &[3], None))
            .await
            .unwrap();
        assert!(reissued.version > removed.version);
        if legacy {
            for (key_version, material_kind) in [(7_i64, "token"), (8_i64, "secret")] {
                session
                    .query_unpaged(
                        "DELETE endpoint_version FROM device_token_endpoint_key_version_lookup \
                     WHERE tenant_id = ? AND app_id = ? AND key_version = ? AND material_kind = ? \
                     AND token_type = ? AND app_sandbox = ? AND token_hash = ?",
                        (
                            old.tenant_id,
                            old.app_id,
                            key_version,
                            material_kind,
                            old.token_type,
                            old.app_sandbox,
                            old.token_hash.as_str(),
                        ),
                    )
                    .await
                    .unwrap();
            }
        }
        live = Some(reissued);
    }
    let reopened = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
    assert_eq!(
        reopened.register_for_device(replacement).await.unwrap(),
        current
    );
    for key_version in [7, 8] {
        let scope = DeviceTokenEndpointKeyVersionScope {
            tenant_id: old.tenant_id,
            app_id: old.app_id,
            key_version,
        };
        let freeze = reopened
            .acquire_key_retirement_freeze(&scope, "interrupted-rotation", Utc::now())
            .await
            .unwrap();
        let proof = reopened
            .record_empty_key_version_proof(&scope, Utc::now())
            .await;
        if let Some(live) = live.as_ref() {
            assert!(matches!(proof, Err(RepositoryError::Validation(message))
                if message == "device-token key version still has endpoint references"));
            assert_eq!(
                reopened.list_for_key_version(&scope).await.unwrap(),
                [live.clone()]
            );
        } else {
            assert_eq!(
                proof
                    .expect("retry must remove the retired generation's key reference")
                    .reference_count,
                0
            );
        }
        assert!(reopened
            .release_key_retirement_freeze(&freeze)
            .await
            .unwrap());
    }
    assert_eq!(
        reopened.list_outbox(&old).await.unwrap().len(),
        2 + usize::from(reissue) + usize::from(skewed_timestamp)
    );
}

/// Independent writers share one current publication, even when rotating between different hashes.
#[tokio::test]
async fn scylla_device_rotation_serializes_competing_tokens_and_preserves_other_slots() {
    use mp_server::repository::DeviceTokenEndpointOwnerScope;

    let left_repository = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
    let right_repository = ScyllaDeviceTokenEndpointRepository::new(scylla_session().await);
    let owner = DeviceTokenOwnerRelation {
        user_id: 51,
        device_id: 61,
    };
    let left = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: 17,
        token_type: 2,
        app_sandbox: false,
        token_hash: "scylla-competing-left".into(),
    };
    let right = DeviceTokenEndpointKey {
        token_hash: "scylla-competing-right".into(),
        ..left.clone()
    };
    let sandbox = DeviceTokenEndpointKey {
        app_sandbox: true,
        ..left.clone()
    };
    let unaffected = left_repository
        .register_for_device(request(sandbox, owner, &[owner], &[3], None))
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        left_repository.register_for_device(request(left.clone(), owner, &[owner], &[1], None)),
        right_repository.register_for_device(request(right.clone(), owner, &[owner], &[2], None)),
    );
    let a = a.unwrap();
    let b = b.unwrap();
    let scope = DeviceTokenEndpointOwnerScope {
        tenant_id: left.tenant_id,
        app_id: left.app_id,
        owner,
    };
    let endpoints = right_repository.list_for_owner(&scope).await.unwrap();
    assert_eq!(endpoints.len(), 2);
    assert!(endpoints.contains(&unaffected));
    let current = endpoints
        .into_iter()
        .find(|endpoint| !endpoint.key.app_sandbox)
        .unwrap();
    let (retired, material) = if current == a {
        (b, [1])
    } else {
        assert_eq!(current, b);
        (a, [2])
    };
    assert!(right_repository.find(&retired.key).await.unwrap().is_none());
    let retry = right_repository
        .register_for_device(request(
            current.key.clone(),
            owner,
            &[owner],
            &material,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(retry, current);
    let reissued = left_repository
        .register_for_device(request(retired.key.clone(), owner, &[owner], &[4], None))
        .await
        .unwrap();
    assert!(reissued.version > retired.version);
    assert!(left_repository.find(&current.key).await.unwrap().is_none());
    assert_eq!(
        left_repository
            .list_outbox(&reissued.key)
            .await
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn scylla_endpoint_repository_serializes_concurrent_same_endpoint_versions() {
    let repository = Arc::new(ScyllaDeviceTokenEndpointRepository::new(
        scylla_session().await,
    ));
    let caller = DeviceTokenOwnerRelation {
        user_id: 31,
        device_id: 41,
    };
    let key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: 31,
        token_type: 3,
        app_sandbox: true,
        token_hash: format!("scylla-concurrent-{}", Uuid::new_v4()),
    };
    let first = repository
        .register(request(key.clone(), caller, &[caller], &[1], None))
        .await
        .expect("seed endpoint");
    let mut tasks = Vec::new();
    for value in 0..8_u8 {
        let repository = Arc::clone(&repository);
        let key = key.clone();
        tasks.push(tokio::spawn(async move {
            repository
                .register(request(
                    key,
                    caller,
                    &[caller],
                    &[value + 2],
                    Some(first.version),
                ))
                .await
        }));
    }
    let mut successes = 0;
    for task in tasks {
        if task.await.expect("concurrent endpoint task").is_ok() {
            successes += 1;
        }
    }
    assert_eq!(successes, 1);
    assert_eq!(repository.find(&key).await.unwrap().unwrap().version, 2);
    assert_eq!(repository.list_outbox(&key).await.unwrap().len(), 2);
}

/// D-SCY-05 (LWT liveness): under high contention every same-version register races on the same endpoint
/// row and on the shared key-version reservation sets. Paxos contention can make a CAS time out with an
/// unknown outcome; the repository must resolve it by reading back its own intent instead of failing, so
/// that exactly one writer wins and every loser gets a version conflict. Repeated to surface rare
/// interleavings (one 0/8 run was observed in the 2026-10-27 full run).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scylla_endpoint_repository_serializes_same_version_registers_under_load() {
    const ITERATIONS: usize = 50;
    const WRITERS: u8 = 16;
    let repository = Arc::new(ScyllaDeviceTokenEndpointRepository::new(
        scylla_session().await,
    ));
    let caller = DeviceTokenOwnerRelation {
        user_id: 33,
        device_id: 43,
    };
    let tenant_id = Uuid::new_v4();
    for iteration in 0..ITERATIONS {
        let key = DeviceTokenEndpointKey {
            tenant_id,
            app_id: 33,
            token_type: 3,
            app_sandbox: false,
            token_hash: format!("scylla-load-{iteration}-{}", Uuid::new_v4()),
        };
        let first = repository
            .register(request(key.clone(), caller, &[caller], &[1], None))
            .await
            .unwrap_or_else(|error| panic!("iteration {iteration}: seed endpoint: {error}"));
        let barrier = Arc::new(tokio::sync::Barrier::new(usize::from(WRITERS)));
        let mut tasks = Vec::new();
        for value in 0..WRITERS {
            let repository = Arc::clone(&repository);
            let barrier = Arc::clone(&barrier);
            let key = key.clone();
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                repository
                    .register(request(
                        key,
                        caller,
                        &[caller],
                        &[value + 2],
                        Some(first.version),
                    ))
                    .await
            }));
        }
        let mut successes = 0;
        let mut unexpected = Vec::new();
        for task in tasks {
            match task.await.expect("concurrent endpoint task") {
                Ok(_) => successes += 1,
                Err(RepositoryError::Validation(_)) => {}
                Err(error) => unexpected.push(error.to_string()),
            }
        }
        assert!(
            unexpected.is_empty(),
            "iteration {iteration}: losers must see a version conflict, got {unexpected:?}"
        );
        assert_eq!(
            successes, 1,
            "iteration {iteration}: exactly one writer wins"
        );
        let stored = repository.find(&key).await.unwrap().expect("endpoint");
        assert_eq!(stored.version, 2, "iteration {iteration}");
        assert_eq!(
            repository.list_outbox(&key).await.unwrap().len(),
            2,
            "iteration {iteration}: one committed outbox event per committed version"
        );
    }
}

#[tokio::test]
async fn scylla_endpoint_outbox_lease_cas_supports_retry_and_fences_stale_tokens() {
    // Outbox workers claim across tenants, so this test needs its own queue.
    let session = scylla_live_session_without_keyspace().await;
    let keyspace = format!("devtoken_lease_{}", Uuid::new_v4().simple());
    session
        .query_unpaged(
            format!("CREATE KEYSPACE {keyspace} WITH replication = {{'class': 'SimpleStrategy', 'replication_factor': 1}}"),
            &[],
        )
        .await
        .expect("create isolated device-token outbox keyspace");
    session
        .use_keyspace(&keyspace, true)
        .await
        .expect("select isolated device-token outbox keyspace");
    let repository = ScyllaDeviceTokenEndpointRepository::new(session.clone());
    let owner = DeviceTokenOwnerRelation {
        user_id: 71,
        device_id: 81,
    };
    let key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: 41,
        token_type: 2,
        app_sandbox: false,
        token_hash: format!("scylla-outbox-{}", Uuid::new_v4()),
    };

    repository
        .register(request(key.clone(), owner, &[owner], &[8, 8, 8], None))
        .await
        .expect("seed endpoint outbox event");

    let claim_now = Utc::now() + ChronoDuration::seconds(1);
    let first = repository
        .claim_due("scylla-owner-a", claim_now, Duration::from_secs(30), 1)
        .await
        .expect("first lease claim");
    assert_eq!(first.len(), 1);
    let first = &first[0];
    assert_eq!(first.key, key);
    assert_eq!(first.status, DeviceTokenEndpointOutboxStatus::Leased);
    assert_eq!(
        first.lease_expires_at,
        Some(scylla_timestamp(claim_now) + ChronoDuration::seconds(30))
    );
    let first_token = first.lease_token.expect("first lease token");
    assert!(repository
        .claim_due("scylla-owner-b", claim_now, Duration::from_secs(30), 1)
        .await
        .expect("active lease must be hidden")
        .is_empty());

    let reclaim_at = claim_now + ChronoDuration::seconds(30);
    let native = ScyllaDeviceTokenEndpoints::new(session.clone());
    let native_dispatch_store: &dyn DeviceTokenOutboxStore<Error = EndpointStoreError> = &native;
    let reclaimed = native_dispatch_store
        .claim_due("scylla-owner-b", reclaim_at, Duration::from_secs(30), 1)
        .await
        .expect("expired lease should be reclaimed");
    assert_eq!(reclaimed.len(), 1);
    let reclaimed = &reclaimed[0];
    assert_eq!(reclaimed.event_id, first.event_id);
    assert_eq!(
        reclaimed.lease_expires_at,
        Some(scylla_timestamp(reclaim_at) + ChronoDuration::seconds(30))
    );
    let reclaimed_token = reclaimed.lease_token.expect("reclaimed lease token");
    assert!(matches!(
        repository
            .mark_delivery_failed(
                first.event_id,
                "scylla-owner-a",
                &first_token.to_string(),
                "stale lease",
                reclaim_at,
            )
            .await,
        Err(RepositoryError::NotFound(_))
    ));

    repository
        .mark_delivery_failed(
            reclaimed.event_id,
            "scylla-owner-b",
            &reclaimed_token.to_string(),
            "temporary broker failure",
            reclaim_at,
        )
        .await
        .expect("failed delivery should return to pending");

    let retry = repository
        .claim_due("scylla-owner-c", reclaim_at, Duration::from_secs(30), 1)
        .await
        .expect("retry lease claim");
    assert_eq!(retry.len(), 1);
    let retry = &retry[0];
    assert_eq!(retry.event_id, first.event_id);
    let retry_token = retry.lease_token.expect("retry lease token");
    assert_eq!(retry.retry_count, 1);
    assert_eq!(retry.next_attempt_at, scylla_timestamp(reclaim_at));
    assert!(matches!(
        repository
            .mark_delivered(retry.event_id, "scylla-owner-a", &first_token.to_string())
            .await,
        Err(RepositoryError::NotFound(_))
    ));
    native_dispatch_store
        .mark_delivered(retry.event_id, "scylla-owner-c", &retry_token.to_string())
        .await
        .expect("current lease should be acknowledged");

    let events = repository.list_outbox(&key).await.expect("read outbox");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].status, DeviceTokenEndpointOutboxStatus::Delivered);
    assert_eq!(events[0].retry_count, 1);
    let delivered_at = events[0].delivered_at.expect("delivered timestamp");
    assert_eq!(delivered_at.timestamp_subsec_micros() % 1_000, 0);
    session
        .query_unpaged(format!("DROP KEYSPACE {keyspace}"), &[])
        .await
        .expect("drop isolated device-token outbox keyspace");
}
