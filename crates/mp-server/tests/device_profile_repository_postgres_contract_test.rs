#![cfg(feature = "diesel-backend")]

use mp_server::repository::{DatabaseManager, DeviceProfileScope, NewDeviceProfileEntity};
use std::process::Command;
use std::sync::Arc;
use uuid::Uuid;

const RESTART_SEED_TENANT_ENV: &str = "DEVICE_PROFILE_POSTGRES_RESTART_SEED_TENANT";

fn profile(scope: DeviceProfileScope, model: &str) -> NewDeviceProfileEntity {
    NewDeviceProfileEntity {
        scope,
        platform: "ios".to_string(),
        device_model: model.to_string(),
        system_version: "18.0".to_string(),
        app_version: "1.2.3".to_string(),
        locale: "en-US".to_string(),
        capabilities: vec!["calls".to_string(), "push".to_string()],
    }
}

#[tokio::test]
async fn postgres_device_profile_repository_uses_preprovisioned_schema_and_survives_process_restart(
) {
    let manager = DatabaseManager::from_env()
        .await
        .expect("create PostgreSQL DeviceProfile database manager");
    let repository = manager
        .device_profile_repository()
        .expect("resolve PostgreSQL DeviceProfile repository from manager");
    let scope = DeviceProfileScope {
        tenant_id: Uuid::new_v4(),
        app_id: 17,
        user_id: 23,
        device_id: 29,
    };
    if std::env::var_os(RESTART_SEED_TENANT_ENV).is_none() {
        let status = Command::new(std::env::current_exe().expect("current test executable"))
            .arg("postgres_device_profile_repository_uses_preprovisioned_schema_and_survives_process_restart")
            .arg("--exact")
            .arg("--nocapture")
            .arg("--test-threads=1")
            .env(RESTART_SEED_TENANT_ENV, scope.tenant_id.to_string())
            .status()
            .expect("run PostgreSQL DeviceProfile seed process");
        assert!(
            status.success(),
            "PostgreSQL DeviceProfile seed process failed: {status}"
        );

        let restarted = DatabaseManager::from_env()
            .await
            .expect("restart PostgreSQL DeviceProfile database manager")
            .device_profile_repository()
            .expect("resolve PostgreSQL DeviceProfile after process restart");
        assert_eq!(
            restarted
                .find_exact(&scope)
                .await
                .expect("read PostgreSQL DeviceProfile after process restart")
                .expect("target PostgreSQL DeviceProfile must survive process restart")
                .device_model,
            "phone-b"
        );
        return;
    }
    let scope = DeviceProfileScope {
        tenant_id: Uuid::parse_str(
            &std::env::var(RESTART_SEED_TENANT_ENV).expect("restart seed tenant UUID"),
        )
        .expect("valid restart seed tenant UUID"),
        ..scope
    };
    let other_tenant = DeviceProfileScope {
        tenant_id: Uuid::new_v4(),
        ..scope.clone()
    };

    let first = repository
        .upsert(profile(scope.clone(), "phone-a"))
        .await
        .expect("first PostgreSQL DeviceProfile upsert");
    let replacement = repository
        .upsert(profile(scope.clone(), "phone-b"))
        .await
        .expect("same-scope PostgreSQL DeviceProfile replacement");
    repository
        .upsert(profile(other_tenant.clone(), "phone-c"))
        .await
        .expect("other-tenant PostgreSQL DeviceProfile upsert");

    assert_eq!(first.created_at, replacement.created_at);
    assert_eq!(replacement.version, first.version + 1);
    assert_eq!(replacement.device_model, "phone-b");

    assert!(repository
        .find_exact(&other_tenant)
        .await
        .expect("read isolated PostgreSQL DeviceProfile")
        .is_some());
}

#[tokio::test]
async fn postgres_device_profile_repository_serializes_concurrent_same_scope_versions() {
    let repository = Arc::new(
        DatabaseManager::from_env()
            .await
            .expect("create PostgreSQL DeviceProfile manager")
            .device_profile_repository()
            .expect("resolve PostgreSQL DeviceProfile repository"),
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
            .expect("concurrent PostgreSQL upsert task")
            .expect("concurrent PostgreSQL upsert");
    }
    assert_eq!(
        repository
            .find_exact(&scope)
            .await
            .expect("read concurrent PostgreSQL profile")
            .expect("concurrent PostgreSQL profile")
            .version,
        8
    );
}
