//! Ported from the upstream SQLite factory contract (migration S2, Q7-A): the PostgreSQL DatabaseManager must
//! expose the native policy-event outbox that the policy aggregate writes in the same transaction.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::{Mutex, OnceLock};

use chrono::Utc;
use mp_server::repository::{AuthorizationPolicyScope, DatabaseManager};
use uuid::Uuid;

fn environment_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

struct EnvRestore {
    name: &'static str,
    previous: Option<String>,
}

impl EnvRestore {
    fn set(name: &'static str, value: String) -> Self {
        let previous = std::env::var(name).ok();
        std::env::set_var(name, value);
        Self { name, previous }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var(self.name, value),
            None => std::env::remove_var(self.name),
        }
    }
}

#[tokio::test]
// Test-only: the std Mutex serializes env/DB state for the whole async test body by design.
#[allow(clippy::await_holding_lock)]
async fn should_return_same_postgres_policy_event_outbox_when_policy_aggregate_persists_intent() {
    let _guard = environment_lock()
        .lock()
        .expect("environment lock poisoned");
    let database_url = pg_test_db::fresh_database_url("policy_event_factory");
    let _backend = EnvRestore::set("DATABASE_BACKEND", "postgres".to_string());
    let _database_url = EnvRestore::set("DATABASE_URL", database_url);

    let result = async {
        let manager = DatabaseManager::from_env().await?;
        let policies = manager.authorization_policy_repository();
        let scope = AuthorizationPolicyScope {
            tenant_id: Uuid::new_v4(),
            app_id: 7001,
            user_id: 9001,
        };
        let actor_session_id = Uuid::new_v4();
        let initial = policies
            .set_policy_and_revoke_expired_sessions(&scope, None, 90, actor_session_id, Utc::now())
            .await?
            .expect("new policy must commit");
        let updated = policies
            .set_policy_and_revoke_expired_sessions(
                &scope,
                Some(initial.policy.version),
                30,
                actor_session_id,
                Utc::now(),
            )
            .await?
            .expect("updated policy must commit");

        let outbox = manager
            .authorization_policy_event_outbox_repository()
            .expect("PostgreSQL policy aggregate must expose its native event outbox");
        outbox.list_by_policy(&scope, updated.policy.version).await
    }
    .await;

    let events = result.expect("PostgreSQL policy event outbox factory contract");
    assert_eq!(events.len(), 1);
}
