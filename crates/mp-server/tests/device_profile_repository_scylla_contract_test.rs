#![cfg(feature = "scylla-backend")]

use mp_server::repository::scylla_impl::ScyllaDeviceProfileRepository;
use mp_server::repository::{
    DatabaseManager, DeviceProfileRepository, DeviceProfileScope, NewDeviceProfileEntity,
};
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use std::env;
use std::process::Command;
use std::sync::Arc;
use uuid::Uuid;

const RESTART_SEED_TENANT_ENV: &str = "DEVICE_PROFILE_SCYLLA_RESTART_SEED_TENANT";

async fn scylla_session() -> Arc<Session> {
    let points = env::var("SCYLLA_CONTACT_POINTS")
        .expect("Scylla DeviceProfile contract requires SCYLLA_CONTACT_POINTS");
    let keyspace = env::var("SCYLLA_KEYSPACE")
        .expect("Scylla DeviceProfile contract requires SCYLLA_KEYSPACE");
    let nodes = points.split(',').collect::<Vec<_>>();
    Arc::new(
        SessionBuilder::new()
            .known_nodes(&nodes)
            .use_keyspace(&keyspace, true)
            .build()
            .await
            .expect("Scylla DeviceProfile contract requires a live preprovisioned keyspace"),
    )
}

fn profile(scope: DeviceProfileScope, model: &str) -> NewDeviceProfileEntity {
    NewDeviceProfileEntity {
        scope,
        platform: "android".to_string(),
        device_model: model.to_string(),
        system_version: "15".to_string(),
        app_version: "1.2.3".to_string(),
        locale: "en-US".to_string(),
        capabilities: vec!["calls".to_string(), "push".to_string()],
    }
}

#[tokio::test]
async fn scylla_device_profile_repository_uses_preprovisioned_schema_and_survives_process_restart()
{
    let scope = DeviceProfileScope {
        tenant_id: Uuid::new_v4(),
        app_id: 17,
        user_id: 23,
        device_id: 29,
    };
    if env::var_os(RESTART_SEED_TENANT_ENV).is_none() {
        let status = Command::new(env::current_exe().expect("current test executable"))
            .arg("scylla_device_profile_repository_uses_preprovisioned_schema_and_survives_process_restart")
            .arg("--exact")
            .arg("--nocapture")
            .arg("--test-threads=1")
            .env(RESTART_SEED_TENANT_ENV, scope.tenant_id.to_string())
            .status()
            .expect("run ScyllaDB DeviceProfile seed process");
        assert!(
            status.success(),
            "ScyllaDB DeviceProfile seed process failed: {status}"
        );

        let restarted = ScyllaDeviceProfileRepository::new(scylla_session().await);
        assert_eq!(
            restarted
                .find_exact(&scope)
                .await
                .expect("read ScyllaDB DeviceProfile after process restart")
                .expect("target ScyllaDB DeviceProfile must survive process restart")
                .device_model,
            "phone-b"
        );
        return;
    }

    let scope = DeviceProfileScope {
        tenant_id: Uuid::parse_str(
            &env::var(RESTART_SEED_TENANT_ENV).expect("restart seed tenant UUID"),
        )
        .expect("valid restart seed tenant UUID"),
        ..scope
    };
    let manager = DatabaseManager::from_env()
        .await
        .expect("create ScyllaDB DeviceProfile database manager");
    let repository = manager
        .device_profile_repository()
        .expect("resolve ScyllaDB DeviceProfile repository from manager");
    let other_tenant = DeviceProfileScope {
        tenant_id: Uuid::new_v4(),
        ..scope.clone()
    };

    let first = repository
        .upsert(profile(scope.clone(), "phone-a"))
        .await
        .expect("first Scylla DeviceProfile upsert");
    let replacement = repository
        .upsert(profile(scope.clone(), "phone-b"))
        .await
        .expect("same-scope Scylla DeviceProfile replacement");
    repository
        .upsert(profile(other_tenant.clone(), "phone-c"))
        .await
        .expect("other-tenant Scylla DeviceProfile upsert");

    assert_eq!(first.created_at, replacement.created_at);
    assert_eq!(replacement.version, first.version + 1);
    assert_eq!(replacement.device_model, "phone-b");

    assert!(repository
        .find_exact(&other_tenant)
        .await
        .expect("read isolated Scylla DeviceProfile")
        .is_some());
}

#[tokio::test]
async fn scylla_device_profile_repository_serializes_concurrent_same_scope_versions() {
    let repository = Arc::new(
        DatabaseManager::from_env()
            .await
            .expect("create ScyllaDB DeviceProfile manager")
            .device_profile_repository()
            .expect("resolve ScyllaDB DeviceProfile repository"),
    );
    let scope = DeviceProfileScope {
        tenant_id: Uuid::new_v4(),
        app_id: 31,
        user_id: 41,
        device_id: 51,
    };
    let mut tasks = Vec::new();
    for index in 0..8 {
        let repository = Arc::clone(&repository);
        let scope = scope.clone();
        tasks.push(tokio::spawn(async move {
            repository
                .upsert(profile(scope, &format!("concurrent-{index}")))
                .await
        }));
    }
    for task in tasks {
        task.await
            .expect("concurrent ScyllaDB upsert task")
            .expect("concurrent ScyllaDB upsert");
    }
    assert_eq!(
        repository
            .find_exact(&scope)
            .await
            .expect("read concurrent ScyllaDB profile")
            .expect("concurrent ScyllaDB profile")
            .version,
        8
    );
}
