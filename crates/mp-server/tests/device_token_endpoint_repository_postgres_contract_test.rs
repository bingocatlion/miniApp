#![cfg(feature = "diesel-backend")]

// Generic endpoint contracts run on PostgreSQL and ScyllaDB in storage_parity_contract_test (ADR-0022 O-6);
// this suite keeps the PostgreSQL process-restart durability check.
#[allow(dead_code)]
#[path = "support/device_token_endpoint_sql_contract.rs"]
mod contract;

use mp_server::db::DbConnection;
use mp_server::repository::diesel_impl::DieselDeviceTokenEndpointRepository;
use std::process::Command;
use std::sync::Arc;
use uuid::Uuid;

const RESTART_TENANT_ENV: &str = "DEVICE_TOKEN_ENDPOINT_POSTGRES_RESTART_TENANT";

fn repository() -> contract::Repository {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL is required");
    let pool = diesel::r2d2::Pool::builder()
        .max_size(4)
        .build(diesel::r2d2::ConnectionManager::<DbConnection>::new(url))
        .expect("PostgreSQL pool");
    Arc::new(DieselDeviceTokenEndpointRepository::new(pool))
}

#[tokio::test]
async fn postgres_endpoint_is_tenant_isolated_and_survives_process_restart() {
    let tenant_id = Uuid::new_v4();
    if std::env::var_os(RESTART_TENANT_ENV).is_none() {
        let status = Command::new(std::env::current_exe().expect("current test executable"))
            .arg("postgres_endpoint_is_tenant_isolated_and_survives_process_restart")
            .arg("--exact")
            .arg("--nocapture")
            .arg("--test-threads=1")
            .env(RESTART_TENANT_ENV, tenant_id.to_string())
            .status()
            .expect("run PostgreSQL endpoint seed process");
        assert!(
            status.success(),
            "PostgreSQL endpoint seed failed: {status}"
        );
        let repository = repository();
        let key = contract::key(19, 2, false, "pg-restart");
        let key = mp_server::repository::DeviceTokenEndpointKey { tenant_id, ..key };
        contract::assert_endpoint_is_tenant_isolated(&repository, &key).await;
        return;
    }
    let tenant_id =
        Uuid::parse_str(&std::env::var(RESTART_TENANT_ENV).unwrap()).expect("restart tenant");
    let key = contract::key(19, 2, false, "pg-restart");
    let key = mp_server::repository::DeviceTokenEndpointKey { tenant_id, ..key };
    let repository = repository();
    repository
        .register(contract::request(
            key.clone(),
            mp_server::repository::DeviceTokenOwnerRelation {
                user_id: 9,
                device_id: 13,
            },
        ))
        .await
        .expect("seed PostgreSQL endpoint");
}

#[cfg(feature = "im")]
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

/// Proves rotation through a restricted IM connection while preserving unrelated owners.
#[cfg(feature = "im")]
#[tokio::test]
async fn postgres_should_replace_only_the_current_device_token_in_its_scope() {
    use diesel::connection::SimpleConnection;
    use diesel::{Connection, PgConnection};
    use mp_server::repository::{
        DeviceTokenEndpointOutboxKind, DeviceTokenEndpointOwnerScope,
        DeviceTokenEndpointRepository, DeviceTokenOwnerRelation, ReencryptDeviceTokenEndpoint,
        RegisterDeviceTokenEndpoint,
    };
    use std::collections::BTreeSet;

    let url = pg_test_db::fresh_database_url_with_runner("device_token_rotation");
    let tenant_id: Uuid = pg_test_db::DEFAULT_TEST_TENANT.parse().unwrap();
    let host = 81;
    let other_host = 82;
    let mut setup = PgConnection::establish(&url).unwrap();
    setup
        .batch_execute(&format!(
            "INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
          VALUES ('{tenant_id}', {host}, mp_platform.uuid_v7(), 'sandbox'),
                 ('{tenant_id}', {other_host}, mp_platform.uuid_v7(), 'sandbox');"
        ))
        .unwrap();
    let pool = |url| {
        diesel::r2d2::Pool::builder()
            .max_size(4)
            .build(diesel::r2d2::ConnectionManager::<PgConnection>::new(url))
            .unwrap()
    };
    let admin = DieselDeviceTokenEndpointRepository::new(pool(url.clone()));
    let serving_pool = pool(format!(
        "{url}&options=-c%20role%3Dab_im_app%20-c%20search_path%3Dab_im%2Cpublic"
    ));
    let reader = DieselDeviceTokenEndpointRepository::new(serving_pool.clone());
    let independent =
        mp_im::push::postgres_endpoints::PostgresDeviceTokenEndpoints::new(serving_pool);
    let caller = DeviceTokenOwnerRelation {
        user_id: 9,
        device_id: 13,
    };
    let peer = DeviceTokenOwnerRelation {
        user_id: 11,
        device_id: 14,
    };
    let previous_login = DeviceTokenOwnerRelation {
        user_id: 10,
        device_id: caller.device_id,
    };
    let key = |app, channel, value| mp_server::repository::DeviceTokenEndpointKey {
        tenant_id,
        ..contract::key(app, channel, false, value)
    };
    let old = key(host, 2, "old-fcm");
    let second_channel = key(host, 1, "apns");
    let foreign_host = key(other_host, 2, "other-host-fcm");
    admin
        .register(RegisterDeviceTokenEndpoint {
            owner_snapshot: BTreeSet::from([caller, previous_login, peer]),
            ..contract::request(old.clone(), caller)
        })
        .await
        .unwrap();
    for key in [&second_channel, &foreign_host] {
        admin
            .register(contract::request(key.clone(), caller))
            .await
            .unwrap();
    }
    let original_channel = admin.find(&second_channel).await.unwrap().unwrap();
    let reencrypted = admin
        .reencrypt(ReencryptDeviceTokenEndpoint {
            key: second_channel.clone(),
            expected_version: original_channel.version,
            expected_token_key_version: original_channel.token_key_version,
            expected_secret_key_version: original_channel.secret_key_version,
            encrypted_token: vec![12, 34],
            token_key_version: original_channel.token_key_version + 1,
            encrypted_secret: original_channel.encrypted_secret,
            secret_key_version: original_channel.secret_key_version,
        })
        .await
        .unwrap();
    assert_eq!(reencrypted.created_at, original_channel.created_at);
    assert_eq!(
        admin.find(&second_channel).await.unwrap(),
        Some(reencrypted)
    );

    let new = key(host, 2, "new-fcm");
    let registered = independent
        .register_for_device(contract::request(new.clone(), caller))
        .await
        .expect("register fresh token with a restricted IM role");
    assert_eq!(admin.find(&new).await.unwrap(), Some(registered));
    let claim = DeviceTokenEndpointOwnerScope {
        tenant_id,
        app_id: host,
        owner: caller,
    };
    let mut actual: Vec<_> = reader
        .list_for_owner(&claim)
        .await
        .unwrap()
        .into_iter()
        .map(|endpoint| endpoint.key.token_hash)
        .collect();
    let mut expected = vec![new.token_hash.clone(), second_channel.token_hash.clone()];
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected);
    assert_eq!(
        admin.find(&old).await.unwrap().unwrap().owner_snapshot,
        BTreeSet::from([peer])
    );
    assert_eq!(
        admin
            .find(&foreign_host)
            .await
            .unwrap()
            .unwrap()
            .owner_snapshot,
        BTreeSet::from([caller])
    );
    let old_events = admin.list_outbox(&old).await.unwrap();
    assert!(old_events.iter().any(|event| event.kind
        == DeviceTokenEndpointOutboxKind::OwnerRemoved
        && event.version == 2));
    let new_events = admin.list_outbox(&new).await.unwrap();
    assert!(new_events.iter().any(
        |event| event.kind == DeviceTokenEndpointOutboxKind::Registered && event.version == 1
    ));

    let repeated = reader
        .register_for_device(contract::request(new.clone(), caller))
        .await
        .unwrap();
    assert_eq!(repeated.version, 1);
    assert_eq!(admin.list_outbox(&new).await.unwrap().len(), 1);

    let stolen = reader
        .register_for_device(RegisterDeviceTokenEndpoint {
            expected_version: Some(2),
            ..contract::request(old.clone(), caller)
        })
        .await;
    assert!(
        matches!(stolen, Err(mp_server::repository::RepositoryError::Validation(ref reason))
        if reason == "device-token endpoint belongs to a different device")
    );

    let wrong_tenant = mp_server::repository::DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        ..new.clone()
    };
    let rejected = reader
        .register_for_device(contract::request(wrong_tenant.clone(), caller))
        .await;
    assert!(
        matches!(rejected, Err(mp_server::repository::RepositoryError::Validation(ref reason))
        if reason == "device-token app scope mismatch")
    );
    assert!(admin.find(&wrong_tenant).await.unwrap().is_none());

    let rollback = key(host, 2, "failed-fcm-rotation");
    setup
        .batch_execute(&format!(
            "ALTER TABLE ab_im.device_token_endpoint_outbox
             ADD CONSTRAINT fixture_reject_old_removal
             CHECK (token_hash <> '{}' OR kind <> 'endpoint_removed')",
            new.token_hash
        ))
        .unwrap();
    assert!(reader
        .register_for_device(contract::request(rollback.clone(), caller))
        .await
        .is_err());
    assert!(admin.find(&rollback).await.unwrap().is_none());
    assert!(admin.list_outbox(&rollback).await.unwrap().is_empty());
    assert!(admin.find(&new).await.unwrap().is_some());
    setup.batch_execute("ALTER TABLE ab_im.device_token_endpoint_outbox DROP CONSTRAINT fixture_reject_old_removal").unwrap();

    let concurrent_a = key(host, 2, "concurrent-fcm-a");
    let concurrent_b = key(host, 2, "concurrent-fcm-b");
    let (a, b) = tokio::join!(
        reader.register_for_device(contract::request(concurrent_a.clone(), caller)),
        reader.register_for_device(contract::request(concurrent_b.clone(), caller)),
    );
    a.unwrap();
    b.unwrap();
    assert_eq!(
        reader
            .list_for_owner(&claim)
            .await
            .unwrap()
            .into_iter()
            .filter(|endpoint| endpoint.key.token_type == 2)
            .count(),
        1,
        "concurrent rotations must leave only the committed current FCM token",
    );
    assert!(admin.find(&new).await.unwrap().is_none());
    let reactivated = reader
        .register_for_device(contract::request(new.clone(), caller))
        .await
        .unwrap();
    assert_eq!(
        reactivated.version, 3,
        "the before-removal version cannot match after reactivation"
    );
    assert!(admin.find(&concurrent_a).await.unwrap().is_none());
    assert!(admin.find(&concurrent_b).await.unwrap().is_none());

    assert!(independent
        .unregister(
            &new,
            caller,
            reactivated.owner_snapshot,
            Some(reactivated.version)
        )
        .await
        .expect("remove the current endpoint with the restricted serving role"));
    assert!(reader.find(&new).await.unwrap().is_none());
    assert!(admin.find(&foreign_host).await.unwrap().is_some());
    assert!(admin.list_outbox(&new).await.unwrap().iter().any(|event| {
        event.kind == DeviceTokenEndpointOutboxKind::EndpointRemoved && event.version == 4
    }));
}
