#![cfg(feature = "scylla-backend")]

use std::env;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use mp_server::errors::ErrorCode;
use mp_server::repository::scylla_impl::{
    ScyllaAuthRefreshSessionRepository, ScyllaAuthSessionOutboxRepository,
};
use mp_server::repository::{
    AuthRefreshSessionRepository, AuthSessionOutboxRepository, AuthSessionScope,
    NewAuthRefreshSessionEntity,
};
use mp_server::services::auth::AuthService;
use scylla::client::execution_profile::ExecutionProfile;
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use uuid::Uuid;

const READY_PATH_ENV: &str = "AUTH_SESSION_OUTBOX_SCYLLA_FAILURE_READY_PATH";
const OUTAGE_GO_PATH_ENV: &str = "AUTH_SESSION_OUTBOX_SCYLLA_FAILURE_OUTAGE_GO_PATH";
const OUTAGE_CHECKED_PATH_ENV: &str = "AUTH_SESSION_OUTBOX_SCYLLA_FAILURE_OUTAGE_CHECKED_PATH";
const RECOVERED_PATH_ENV: &str = "AUTH_SESSION_OUTBOX_SCYLLA_FAILURE_RECOVERED_PATH";

fn required_path(name: &str) -> String {
    env::var(name)
        .unwrap_or_else(|_| panic!("{name} is required for the ScyllaDB Outbox failure contract"))
}

fn required_env(name: &str) -> String {
    env::var(name)
        .unwrap_or_else(|_| panic!("{name} is required for the ScyllaDB Outbox failure contract"))
}

async fn wait_for_path(path: &str, description: &str) {
    tokio::time::timeout(Duration::from_secs(90), async {
        while !Path::new(path).exists() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {description}"));
}

async fn session_for_keyspace(
    contact_points: &str,
    keyspace: &str,
    outage_timeout: Option<Duration>,
) -> Arc<Session> {
    let nodes = contact_points.split(',').collect::<Vec<_>>();
    let mut builder = SessionBuilder::new()
        .known_nodes(&nodes)
        .use_keyspace(keyspace, true)
        .connection_timeout(Duration::from_secs(2));
    if let Some(timeout) = outage_timeout {
        let profile = ExecutionProfile::builder()
            // Bound only the deliberate outage window in this test-owned client.
            .request_timeout(Some(timeout))
            .build();
        builder = builder.default_execution_profile_handle(profile.into_handle());
    }
    Arc::new(
        builder
            .build()
            .await
            .expect("connect task-owned ScyllaDB contract keyspace"),
    )
}

/// A CQL health probe can succeed shortly before the native driver's first
/// connection pool is ready after a node restart. Retry only recovery readback.
async fn recovered_session_for_keyspace(contact_points: &str, keyspace: &str) -> Arc<Session> {
    let nodes = contact_points.split(',').collect::<Vec<_>>();
    let mut last_error = None;
    for _ in 0..120 {
        match SessionBuilder::new()
            .known_nodes(&nodes)
            .use_keyspace(keyspace, true)
            .connection_timeout(Duration::from_secs(2))
            .build()
            .await
        {
            Ok(session) => return Arc::new(session),
            Err(error) => {
                last_error = Some(error);
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }
    panic!(
        "reconnect task-owned ScyllaDB after Outbox outage: {:?}",
        last_error
    );
}

#[tokio::test]
async fn scylla_native_outbox_driver_outage_maps_to_service_unavailable_without_revoking() {
    if env::var("AUTH_SESSION_OUTBOX_SCYLLA_FAILURE_REQUIRED").as_deref() != Ok("1") {
        return;
    }

    let ready_path = required_path(READY_PATH_ENV);
    let outage_go_path = required_path(OUTAGE_GO_PATH_ENV);
    let outage_checked_path = required_path(OUTAGE_CHECKED_PATH_ENV);
    let recovered_path = required_path(RECOVERED_PATH_ENV);
    let contact_points = required_env("SCYLLA_CONTACT_POINTS");
    let keyspace = required_env("SCYLLA_KEYSPACE");
    let scope = AuthSessionScope {
        tenant_id: Uuid::new_v4(),
        app_id: 9_603_001,
        user_id: 9_603_002,
        device_id: 9_603_003,
        protocol_session_id: 9_603_004,
        auth_session_id: Uuid::new_v4(),
    };

    let seed_session = session_for_keyspace(&contact_points, &keyspace, None).await;
    let refresh = ScyllaAuthRefreshSessionRepository::new(Arc::clone(&seed_session));
    refresh
        .upsert(NewAuthRefreshSessionEntity {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
            device_id: scope.device_id,
            protocol_session_id: scope.protocol_session_id,
            auth_session_id: scope.auth_session_id,
            token_hash: format!("scylla-outbox-failure-{}", scope.auth_session_id),
            token_prefix: "scylla-outbox-failure".to_string(),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at: Utc::now() + ChronoDuration::days(1),
        })
        .await
        .expect("seed active ScyllaDB authorization session");
    let seed_outbox = ScyllaAuthSessionOutboxRepository::new(Arc::clone(&seed_session));
    assert!(seed_outbox
        .list_by_authorization_session(scope.app_id, scope.auth_session_id)
        .await
        .expect("initialize native ScyllaDB Outbox schema before outage")
        .is_empty());

    let outage_session =
        session_for_keyspace(&contact_points, &keyspace, Some(Duration::from_millis(750))).await;
    std::fs::write(&ready_path, b"seeded")
        .expect("signal runner that the ScyllaDB session is seeded");
    wait_for_path(
        &outage_go_path,
        "the runner to stop its task-owned ScyllaDB",
    )
    .await;

    let auth = AuthService::new().with_auth_session_outbox_repository(Arc::new(
        ScyllaAuthSessionOutboxRepository::new(outage_session),
    ));
    assert_eq!(
        auth.revoke_current_session_with_outbox(&scope, "test_driver_outage")
            .await,
        Err(ErrorCode::ServiceUnavailable),
        "native ScyllaDB Outbox driver outage must fail closed at the service boundary"
    );
    std::fs::write(&outage_checked_path, b"service-unavailable")
        .expect("signal runner that the native outage assertion completed");
    wait_for_path(
        &recovered_path,
        "the runner to restart its task-owned ScyllaDB",
    )
    .await;

    let recovered_session = recovered_session_for_keyspace(&contact_points, &keyspace).await;
    let recovered_refresh = ScyllaAuthRefreshSessionRepository::new(Arc::clone(&recovered_session));
    let recovered_outbox = ScyllaAuthSessionOutboxRepository::new(Arc::clone(&recovered_session));
    assert!(recovered_refresh
        .validate_active(&scope)
        .await
        .expect("read ScyllaDB session after native Outbox outage"));
    assert!(recovered_outbox
        .list_by_authorization_session(scope.app_id, scope.auth_session_id)
        .await
        .expect("read ScyllaDB Outbox after native Outbox outage")
        .is_empty());
    recovered_session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop ScyllaDB Outbox failure contract keyspace");
}
