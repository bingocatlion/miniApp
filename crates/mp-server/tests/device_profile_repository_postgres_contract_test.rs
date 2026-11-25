#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_query,
    sql_types::Bool,
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::db::DbConnection;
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

#[derive(QueryableByName)]
struct ProfileVisibility {
    #[diesel(sql_type = Bool)]
    isolated: bool,
}

/// Exercises normal profile reads and writes through a non-owner IM login subject to RLS.
#[tokio::test]
async fn should_persist_device_profile_when_im_login_is_subject_to_rls() {
    // given
    let database_url = pg_test_db::fresh_database_url("device_profile_rls");
    let login = format!("im_profile_{}", Uuid::now_v7().simple());
    PgConnection::establish(&database_url)
        .unwrap()
        .batch_execute(&format!(
            "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT ab_im_app TO {login};"
        ))
        .unwrap();
    let mut app_url = url::Url::parse(&database_url).unwrap();
    app_url.set_username(&login).unwrap();
    app_url.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<DbConnection>::new(app_url.to_string()))
        .unwrap();
    let repository = DatabaseManager::with_diesel_pool(pool.clone())
        .device_profile_repository()
        .unwrap();
    let scope = DeviceProfileScope {
        tenant_id: Uuid::now_v7(),
        app_id: 17,
        user_id: 23,
        device_id: 29,
    };
    let other = DeviceProfileScope {
        tenant_id: Uuid::now_v7(),
        ..scope.clone()
    };

    // when
    let receipt = repository
        .upsert(profile(scope.clone(), "scoped-device"))
        .await
        .expect("complete server-issued scope must pass RLS");

    // then
    assert_eq!(receipt.scope, scope);
    assert_eq!(receipt.version, 1);
    assert!(repository.find_exact(&other).await.unwrap().is_none());
    let mut connection = pool.get().unwrap();
    let check = sql_query(
        "SELECT current_user = $1
            AND NOT EXISTS(SELECT 1 FROM ab_im.device_profile_records) AS isolated",
    )
    .bind::<diesel::sql_types::Text, _>(&login)
    .get_result::<ProfileVisibility>(&mut connection)
    .unwrap();
    assert!(check.isolated, "tenant scope must end with the transaction");
    connection
        .batch_execute("SET search_path TO public")
        .unwrap();
    drop(connection);
    assert_eq!(
        repository
            .find_exact(&scope)
            .await
            .unwrap()
            .unwrap()
            .device_model,
        "scoped-device"
    );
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
    let mut versions = Vec::new();
    for task in tasks {
        let receipt = task
            .await
            .expect("concurrent PostgreSQL upsert task")
            .expect("concurrent PostgreSQL upsert");
        versions.push(receipt.version);
    }
    versions.sort_unstable();
    assert_eq!(versions, (1..=8).collect::<Vec<_>>());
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
