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
