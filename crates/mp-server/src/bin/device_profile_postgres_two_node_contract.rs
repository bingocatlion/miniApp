//! PostgreSQL DeviceProfile cross-process readback contract.

#[path = "support/device_profile_two_node_handler_support.rs"]
mod handler_support;

#[cfg(feature = "diesel-backend")]
mod enabled {
    use std::env;
    use std::sync::Arc;

    use diesel::connection::SimpleConnection;
    use diesel::prelude::*;
    use diesel::sql_types::BigInt;
    use diesel::Connection;
    use im_protocol::error::ProtocolError;
    use mp_server::repository::{DatabaseManager, DeviceProfileRepository, DeviceProfileScope};
    use uuid::Uuid;

    fn required(name: &str) -> String {
        env::var(name).unwrap_or_else(|_| panic!("{name} is required"))
    }

    fn scope() -> DeviceProfileScope {
        DeviceProfileScope {
            tenant_id: Uuid::parse_str(&required("DEVICE_PROFILE_POSTGRES_TENANT_ID"))
                .expect("tenant UUID"),
            app_id: required("DEVICE_PROFILE_POSTGRES_APP_ID")
                .parse()
                .expect("app id"),
            user_id: required("DEVICE_PROFILE_POSTGRES_USER_ID")
                .parse()
                .expect("user id"),
            device_id: required("DEVICE_PROFILE_POSTGRES_DEVICE_ID")
                .parse()
                .expect("device id"),
        }
    }

    fn migrate() {
        let mut connection = mp_server::db::DbConnection::establish(&required("DATABASE_URL"))
            .expect("PostgreSQL migration connection");
        connection
            .batch_execute(include_str!(
                "../../migrations-im/2026-08-13-000028_create_device_profile_records/up.sql"
            ))
            .expect("device-profile PostgreSQL migration");
        connection
            .batch_execute(include_str!(
                "../../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"
            ))
            .expect("auth-session outbox PostgreSQL migration");
        connection
            .batch_execute(include_str!(
                "../../migrations-im/2026-08-06-000026_create_authorization_policy_event_outbox/up.sql"
            ))
            .expect("authorization-policy event outbox PostgreSQL migration");
    }

    #[derive(QueryableByName)]
    struct CountRow {
        #[diesel(sql_type = BigInt)]
        count: i64,
    }

    fn assert_outboxes_empty() {
        let mut connection = mp_server::db::DbConnection::establish(&required("DATABASE_URL"))
            .expect("PostgreSQL outbox assertion connection");
        let auth_session_count =
            diesel::sql_query("SELECT COUNT(*) AS count FROM auth_session_outbox")
                .get_result::<CountRow>(&mut connection)
                .expect("count auth-session outbox")
                .count;
        let authorization_policy_count =
            diesel::sql_query("SELECT COUNT(*) AS count FROM authorization_policy_event_outbox")
                .get_result::<CountRow>(&mut connection)
                .expect("count authorization-policy event outbox")
                .count;
        assert_eq!(auth_session_count, 0, "auth_session_outbox must stay empty");
        assert_eq!(
            authorization_policy_count, 0,
            "authorization_policy_event_outbox must stay empty"
        );
    }

    async fn repository() -> Arc<dyn DeviceProfileRepository> {
        DatabaseManager::from_env()
            .await
            .expect("create PostgreSQL DeviceProfile manager")
            .device_profile_repository()
            .expect("resolve PostgreSQL DeviceProfile repository")
    }

    async fn assert_profile_absent(
        repository: &Arc<dyn DeviceProfileRepository>,
        scope: &DeviceProfileScope,
        message: &str,
    ) {
        assert!(
            repository
                .find_exact(scope)
                .await
                .expect("read PostgreSQL profile after failed InitConnection")
                .is_none(),
            "{message}",
        );
        assert_outboxes_empty();
    }

    async fn create(scope: DeviceProfileScope) {
        migrate();
        let repository = repository().await;
        let cancelled = super::handler_support::invoke_cancelled_handler(
            Arc::clone(&repository),
            &scope,
            "cancelled-node",
        )
        .await;
        assert!(matches!(
            cancelled,
            Err(ProtocolError::RpcError { code: 408, ref message }) if message == "RPC_CANCELLED"
        ));
        assert_profile_absent(
            &repository,
            &scope,
            "profile must stay absent after cancelled InitConnection",
        )
        .await;
        let deadline = super::handler_support::invoke_deadline_handler(
            Arc::clone(&repository),
            &scope,
            "deadline-node",
        )
        .await;
        assert!(matches!(
            deadline,
            Err(ProtocolError::RpcError { code: 408, ref message }) if message == "RPC_DEADLINE_EXCEEDED"
        ));
        assert_profile_absent(
            &repository,
            &scope,
            "profile must stay absent after deadline InitConnection",
        )
        .await;
        let response =
            super::handler_support::invoke_handler(Arc::clone(&repository), &scope, "node-a").await;
        assert_eq!(response.result, b"handler-nested-response");
        let created = repository
            .find_exact(&scope)
            .await
            .expect("read handler-created profile")
            .expect("handler-created profile");
        assert_eq!(created.version, 1);
        let other_tenant = DeviceProfileScope {
            tenant_id: Uuid::new_v4(),
            ..scope
        };
        super::handler_support::invoke_handler(
            Arc::clone(&repository),
            &other_tenant,
            "other-tenant",
        )
        .await;
        assert!(repository
            .find_exact(&other_tenant)
            .await
            .expect("read isolated profile")
            .is_some());
        assert_outboxes_empty();
        println!("created pid={} version=1", std::process::id());
    }

    async fn node_b_read(scope: DeviceProfileScope) {
        let repository = repository().await;
        let before = repository
            .find_exact(&scope)
            .await
            .expect("read node-a profile")
            .expect("node-a profile must persist for node-b");
        assert_eq!(before.device_model, "node-a");
        assert_eq!(before.version, 1);
        let response =
            super::handler_support::invoke_handler(Arc::clone(&repository), &scope, "node-b").await;
        assert_eq!(response.result, b"handler-nested-response");
        let replaced = repository
            .find_exact(&scope)
            .await
            .expect("read node-b profile")
            .expect("node-b profile");
        assert_eq!(replaced.device_model, "node-b");
        assert_eq!(replaced.version, 2);
        assert_eq!(replaced.created_at, before.created_at);
        println!("node_b_read pid={} version=2", std::process::id());
    }

    async fn node_a_recover(scope: DeviceProfileScope) {
        let repository = repository().await;
        let recovered = repository
            .find_exact(&scope)
            .await
            .expect("read node-b replacement")
            .expect("node-b replacement must survive node-a recovery");
        assert_eq!(recovered.device_model, "node-b");
        assert_eq!(recovered.version, 2);
        println!("node_a_recover pid={} version=2", std::process::id());
    }

    pub async fn run() {
        let scope = scope();
        match required("DEVICE_PROFILE_POSTGRES_TWO_NODE_PHASE").as_str() {
            "create" => create(scope).await,
            "node_b_read" => node_b_read(scope).await,
            "node_a_recover" => node_a_recover(scope).await,
            phase => panic!("unsupported DeviceProfile PostgreSQL two-node phase {phase}"),
        }
    }
}

#[cfg(feature = "diesel-backend")]
#[tokio::main]
async fn main() {
    enabled::run().await;
}

#[cfg(not(feature = "diesel-backend"))]
fn main() {
    panic!("device_profile_postgres_two_node_contract requires diesel-backend");
}
