//! Shared PostgreSQL / ScyllaDB repository contracts (ADR-0022, O-6): every contract in
//! `support/storage_parity_contract*.rs` (and the endpoint contracts in
//! `support/device_token_endpoint_{sql,key_version}_contract.rs`) runs with identical assertions against both
//! backends.
//!
//! * PostgreSQL: always compiled (default `diesel-backend`); needs TEST_DATABASE_URL/DATABASE_URL (a throwaway
//!   server from `scripts/migrate/test-env.sh`; each test gets a fresh migrated database).
//! * ScyllaDB: compiled with `--features scylla-backend`; needs SCYLLA_CONTACT_POINTS (test-env.sh with
//!   MP_TEST_ENV_SCYLLA=1). Each test uses its own fresh keyspace (the global due/expiry queues of the outbox
//!   contracts therefore only hold that test's rows). Without contact points the Scylla tests skip, unless
//!   STORAGE_PARITY_SCYLLA_REQUIRED=1 (set by scripts/migrate/run-scylla-tests.sh), which fails them.
//!
//! The dialog contract (tests/common/dialog_repository_contract.rs) is shared by the two dialog suites.
//! Backend-only behaviour (restart durability, LWT fencing, due shards, repair queues, SQL schema/indexes,
//! transaction rollback, slow-query labels) stays in the per-backend suites.

#[path = "support/storage_parity_contract_auth.rs"]
mod auth_contract;
#[path = "support/storage_parity_contract.rs"]
mod contract;
#[cfg(feature = "im")]
#[allow(dead_code)]
#[path = "support/device_token_endpoint_sql_contract.rs"]
mod endpoint_contract;
#[cfg(feature = "im")]
#[path = "support/storage_parity_contract_im.rs"]
mod im_contract;
#[cfg(feature = "im")]
#[path = "support/device_token_endpoint_key_version_contract.rs"]
mod key_version_contract;

#[cfg(feature = "scylla-backend")]
#[path = "support/scylla_migrations.rs"]
mod scylla_migrations;

#[cfg(feature = "diesel-backend")]
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[cfg(feature = "diesel-backend")]
mod postgres {
    use super::{auth_contract, contract, pg_test_db};
    #[cfg(feature = "im")]
    use super::{endpoint_contract, im_contract, key_version_contract};
    #[cfg(feature = "im")]
    use chrono::{DateTime, Utc};
    #[cfg(feature = "im")]
    use diesel::sql_types::{BigInt, Integer, Text, Timestamptz};
    #[cfg(feature = "im")]
    use diesel::{sql_query, OptionalExtension, RunQueryDsl};
    #[cfg(feature = "im")]
    use futures_util::future::BoxFuture;
    #[cfg(feature = "im")]
    use mp_server::db::DbPool;
    use mp_server::repository::diesel_impl::{
        DieselAuthRefreshSessionRepository, DieselTenantRepository, DieselUserRepository,
    };
    #[cfg(feature = "im")]
    use mp_server::repository::diesel_impl::{
        DieselDeviceTokenEndpointRepository, DieselMessageRepository,
        DieselModerationReportOutboxRepository, PostgresAuthorizationPolicyRepository,
    };
    #[cfg(feature = "im")]
    use mp_server::repository::{AuthSessionScope, AuthorizationPolicyScope};
    #[cfg(feature = "im")]
    use std::sync::Arc;
    #[cfg(feature = "im")]
    use uuid::Uuid;

    /// Runtime for the async contracts (diesel repositories use spawn_blocking internally).
    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("build tokio runtime")
    }

    /// Run one blocking SQL statement against the pool on the blocking pool.
    #[cfg(feature = "im")]
    fn blocking_sql(
        pool: DbPool,
        f: impl FnOnce(&mut mp_server::db::DbConnection) + Send + 'static,
    ) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                f(&mut pg_test_db::checkout(&pool, "storage parity hook"))
            })
            .await
            .expect("PostgreSQL hook task");
        })
    }

    /// Backdate hook: `last_seen_at` of the session identified by its token hash.
    #[cfg(feature = "im")]
    fn backdate(
        pool: DbPool,
    ) -> impl Fn(AuthSessionScope, String, DateTime<Utc>) -> BoxFuture<'static, ()> + Sync {
        move |_scope, token_hash, at| {
            blocking_sql(pool.clone(), move |conn| {
                let changed = sql_query(
                    "UPDATE auth_refresh_sessions SET last_seen_at = $1 WHERE token_hash = $2",
                )
                .bind::<Timestamptz, _>(at)
                .bind::<Text, _>(token_hash)
                .execute(conn)
                .expect("backdate PostgreSQL session");
                assert_eq!(changed, 1, "backdate exactly one PostgreSQL session");
            })
        }
    }

    #[cfg(feature = "im")]
    /// PostgreSQL recomputes the expiry deadline in the `authorization_policy_expiry_after_session_write` trigger.
    fn no_reschedule(
        _scope: AuthorizationPolicyScope,
        _at: DateTime<Utc>,
    ) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    #[test]
    fn postgres_tenant_crud_contract() {
        let pool = pg_test_db::fresh_pool("parity_tenant", 4);
        runtime().block_on(contract::tenant_crud_contract(
            &DieselTenantRepository::new(pool),
        ));
    }

    #[test]
    fn postgres_user_lifecycle_contract() {
        let pool = pg_test_db::fresh_pool("parity_user", 4);
        let tenants = DieselTenantRepository::new(pool.clone());
        let users = DieselUserRepository::new(pool);
        runtime().block_on(contract::user_lifecycle_contract(&tenants, &users));
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_message_latest_target_query_is_app_scoped_contract() {
        let pool = pg_test_db::fresh_pool_with_auto_registered_apps("parity_message", 4);
        let repo = DieselMessageRepository::new(pool.clone());
        let set_created_at = move |id: Uuid, at: DateTime<Utc>| {
            blocking_sql(pool.clone(), move |conn| {
                sql_query("UPDATE protocol_messages SET created_at = $1 WHERE id = $2")
                    .bind::<Timestamptz, _>(at)
                    .bind::<diesel::sql_types::Uuid, _>(id)
                    .execute(conn)
                    .expect("set deterministic message created_at");
            })
        };
        runtime().block_on(
            im_contract::message_latest_target_query_is_app_scoped_contract(&repo, &set_created_at),
        );
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_moderation_report_outbox_contract() {
        let pool = pg_test_db::fresh_pool("parity_mod_outbox", 4);
        let repo = DieselModerationReportOutboxRepository::new_postgres(pool);
        runtime().block_on(
            im_contract::moderation_report_outbox_is_atomic_idempotent_and_lease_safe_contract(
                &repo,
            ),
        );
    }

    #[cfg(feature = "im")]
    fn endpoints(label: &str) -> endpoint_contract::Repository {
        Arc::new(DieselDeviceTokenEndpointRepository::new(
            pg_test_db::fresh_pool(label, 8),
        ))
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_endpoint_lists_only_exact_owner_scope_contract() {
        let repo = endpoints("parity_ep_owner");
        runtime().block_on(
            im_contract::endpoint_lists_only_endpoints_for_an_exact_owner_scope_contract(
                repo.as_ref(),
            ),
        );
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_endpoint_key_version_lookup_is_tenant_app_scoped_contract() {
        runtime().block_on(
            key_version_contract::key_version_lookup_is_tenant_app_scoped(
                endpoints("parity_ep_kv"),
                "parity-key-version",
            ),
        );
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_endpoint_register_is_idempotent_contract() {
        runtime().block_on(
            endpoint_contract::register_is_idempotent_and_emits_one_outbox_intent(
                endpoints("parity_ep_idem"),
                "parity-idempotent",
            ),
        );
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_endpoint_register_replaces_owner_set_and_rejects_stale_cas_contract() {
        runtime().block_on(
            endpoint_contract::register_replaces_owner_set_and_rejects_stale_cas(
                endpoints("parity_ep_replace"),
                "parity-replace",
            ),
        );
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_endpoint_unregister_removes_only_caller_contract() {
        runtime().block_on(
            endpoint_contract::unregister_removes_only_caller_and_finalizes_endpoint(
                endpoints("parity_ep_remove"),
                "parity-remove",
            ),
        );
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_endpoint_invalid_registration_has_no_side_effects_contract() {
        runtime().block_on(
            endpoint_contract::invalid_registration_has_zero_persistence_side_effects(
                endpoints("parity_ep_invalid"),
                "parity-invalid",
            ),
        );
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_endpoint_concurrent_registers_serialize_versions_contract() {
        runtime().block_on(endpoint_contract::concurrent_registers_serialize_versions(
            endpoints("parity_ep_conc"),
            "parity-concurrent",
        ));
    }

    #[test]
    fn postgres_auth_refresh_session_crud_contract() {
        let pool = pg_test_db::fresh_pool("parity_refresh", 4);
        runtime().block_on(auth_contract::auth_refresh_session_crud_contract(
            &DieselAuthRefreshSessionRepository::new(pool),
        ));
    }

    #[cfg(feature = "im")]
    #[derive(diesel::QueryableByName)]
    struct AuditRow {
        #[diesel(sql_type = Integer)]
        old_ttl_days: i32,
        #[diesel(sql_type = Integer)]
        new_ttl_days: i32,
        #[diesel(sql_type = BigInt)]
        policy_version: i64,
        #[diesel(sql_type = Text)]
        actor_session_id: String,
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_policy_aggregate_revokes_only_expired_scopes_contract() {
        let pool = pg_test_db::fresh_pool("parity_policy_agg", 4);
        let policies = PostgresAuthorizationPolicyRepository::new(pool.clone());
        let sessions = DieselAuthRefreshSessionRepository::new(pool.clone());
        let backdate = backdate(pool.clone());
        let outcome = runtime().block_on(
            auth_contract::policy_aggregate_revokes_only_expired_scopes_contract(
                &policies, &sessions, &sessions, &backdate,
            ),
        );
        // PostgreSQL-only follow-up: the aggregate transaction also persists the audit row.
        let audit = sql_query(
            "SELECT old_ttl_days, new_ttl_days, policy_version, actor_session_id::text AS actor_session_id \
             FROM authorization_policy_audit WHERE tenant_id = $1::uuid AND app_id = $2 AND user_id = $3 \
             AND policy_version = $4",
        )
        .bind::<Text, _>(outcome.scope.tenant_id.to_string())
        .bind::<BigInt, _>(outcome.scope.app_id)
        .bind::<BigInt, _>(outcome.scope.user_id)
        .bind::<BigInt, _>(outcome.version)
        .get_result::<AuditRow>(&mut pg_test_db::checkout(&pool, "load policy audit row"))
        .optional()
        .expect("load PostgreSQL policy audit row")
        .expect("aggregate must persist an audit row");
        assert_eq!(audit.old_ttl_days, 90);
        assert_eq!(audit.new_ttl_days, 1);
        assert_eq!(audit.policy_version, 2);
        assert_eq!(audit.actor_session_id, outcome.actor_session_id.to_string());
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_policy_event_outbox_retry_contract() {
        let pool = pg_test_db::fresh_pool("parity_policy_evt", 4);
        let policies = PostgresAuthorizationPolicyRepository::new(pool);
        let events = policies.policy_event_outbox_repository();
        runtime().block_on(
            auth_contract::policy_event_outbox_retry_is_fenced_and_scope_isolated_contract(
                &policies, &events,
            ),
        );
    }

    #[cfg(feature = "im")]
    #[test]
    fn postgres_policy_expiry_claim_contract() {
        let pool = pg_test_db::fresh_pool("parity_policy_exp", 4);
        let policies = PostgresAuthorizationPolicyRepository::new(pool.clone());
        let expiry = policies.policy_expiry_repository();
        let sessions = DieselAuthRefreshSessionRepository::new(pool.clone());
        let backdate = backdate(pool);
        runtime().block_on(
            auth_contract::policy_expiry_claims_once_and_recovers_stale_lease_contract(
                &policies,
                &expiry,
                &sessions,
                &sessions,
                &backdate,
                &no_reschedule,
            ),
        );
    }
}

#[cfg(feature = "scylla-backend")]
mod scylla {
    use super::{auth_contract, contract};
    #[cfg(feature = "im")]
    use super::{endpoint_contract, im_contract, key_version_contract};
    use chrono::{DateTime, Utc};
    use futures_util::future::BoxFuture;
    use mp_server::repository::scylla_impl::{
        self, ScyllaAuthRefreshSessionRepository, ScyllaAuthSessionOutboxRepository,
        ScyllaTenantRepository, ScyllaUserRepository,
    };
    #[cfg(feature = "im")]
    use mp_server::repository::scylla_impl::{
        ScyllaAuthorizationPolicyEventOutboxRepository, ScyllaAuthorizationPolicyExpiryRepository,
        ScyllaAuthorizationPolicyRepository, ScyllaDeviceTokenEndpointRepository,
        ScyllaMessageRepository, ScyllaModerationReportOutboxRepository,
    };
    use mp_server::repository::{AuthSessionScope, AuthorizationPolicyScope};
    use scylla::client::session::Session;
    use scylla::client::session_builder::SessionBuilder;
    use std::sync::Arc;
    use uuid::Uuid;

    /// Session on a fresh keyspace: versioned CQL migrations first (as test-env.sh provisions them), then the
    /// repository schema (scylla_impl::init_schema).
    async fn session(label: &str) -> Option<Arc<Session>> {
        // The scylla module only exists with `scylla-backend`; then the throwaway Scylla is required (no skip).
        let points = std::env::var("SCYLLA_CONTACT_POINTS").expect(
            "SCYLLA_CONTACT_POINTS is required for the Scylla storage parity contracts \
             (MP_TEST_ENV_SCYLLA=1 scripts/migrate/test-env.sh)",
        );
        let nodes: Vec<&str> = points.split(',').collect();
        let keyspace = format!("parity_{label}_{}", contract::unique_suffix());
        let admin = SessionBuilder::new()
            .known_nodes(&nodes)
            .build()
            .await
            .expect("connect ScyllaDB");
        admin
            .query_unpaged(
                format!(
                    "CREATE KEYSPACE IF NOT EXISTS {keyspace} WITH replication = \
                     {{'class': 'SimpleStrategy', 'replication_factor': 1}}"
                ),
                &[],
            )
            .await
            .expect("create parity keyspace");
        let session = SessionBuilder::new()
            .known_nodes(&nodes)
            .use_keyspace(&keyspace, true)
            .build()
            .await
            .expect("connect parity keyspace");
        for (migration, statements) in super::scylla_migrations::versioned_cql() {
            for statement in statements {
                session
                    .query_unpaged(statement.as_str(), &[])
                    .await
                    .unwrap_or_else(|error| {
                        panic!("apply CQL migration {}: {error}", migration.display())
                    });
            }
        }
        scylla_impl::init_schema(&session)
            .await
            .expect("init repository schema");
        Some(Arc::new(session))
    }

    /// Backdate hook: `last_seen_at` of the exact session row (the session row has due_shard 0 / nil event id).
    fn backdate(
        session: Arc<Session>,
    ) -> impl Fn(AuthSessionScope, String, DateTime<Utc>) -> BoxFuture<'static, ()> + Sync {
        move |scope, _token_hash, at| {
            let session = Arc::clone(&session);
            Box::pin(async move {
                session
                    .query_unpaged(
                        "UPDATE auth_session_aggregate SET last_seen_at = ? WHERE tenant_id = ? AND app_id = ? \
                         AND user_id = ? AND device_id = ? AND protocol_session_id = ? AND auth_session_id = ? \
                         AND row_kind = ? AND due_shard = ? AND event_id = ?",
                        (
                            at,
                            scope.tenant_id,
                            scope.app_id,
                            scope.user_id,
                            scope.device_id,
                            scope.protocol_session_id,
                            scope.auth_session_id,
                            "session",
                            0i8,
                            Uuid::nil(),
                        ),
                    )
                    .await
                    .expect("backdate exact Scylla session");
            })
        }
    }

    #[cfg(feature = "im")]
    /// Scylla keeps the expiry deadline in an index that is recomputed explicitly per scope.
    fn reschedule(
        session: Arc<Session>,
    ) -> impl Fn(AuthorizationPolicyScope, DateTime<Utc>) -> BoxFuture<'static, ()> + Sync {
        move |scope, now| {
            let session = Arc::clone(&session);
            Box::pin(async move {
                ScyllaAuthorizationPolicyExpiryRepository::new(session)
                    .reschedule_scope(&scope, now)
                    .await
                    .expect("reschedule Scylla expiry scope");
            })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_tenant_crud_contract() {
        let Some(session) = session("tenant").await else {
            return;
        };
        contract::tenant_crud_contract(&ScyllaTenantRepository::new(session)).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_user_lifecycle_contract() {
        let Some(session) = session("user").await else {
            return;
        };
        let tenants = ScyllaTenantRepository::new(Arc::clone(&session));
        let users = ScyllaUserRepository::new(session);
        contract::user_lifecycle_contract(&tenants, &users).await;
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_message_latest_target_query_is_app_scoped_contract() {
        let Some(session) = session("message").await else {
            return;
        };
        let repo = ScyllaMessageRepository::new(Arc::clone(&session));
        let set_created_at = move |id: Uuid, at: DateTime<Utc>| -> BoxFuture<'static, ()> {
            let session = Arc::clone(&session);
            Box::pin(async move {
                session
                    .query_unpaged(
                        "UPDATE protocol_messages SET created_at = ? WHERE id = ?",
                        (at, id),
                    )
                    .await
                    .expect("set deterministic Scylla message created_at");
            })
        };
        im_contract::message_latest_target_query_is_app_scoped_contract(&repo, &set_created_at)
            .await;
    }

    /// Reads an account's scoped messages before limiting either direction.
    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_recent_account_window_filters_app_before_limit() {
        use mp_server::repository::{MessageRepository, NewMessageEntity};
        let session = session("recent_account").await.expect("ScyllaDB fixture");
        let repo = ScyllaMessageRepository::new(Arc::clone(&session));
        for (app, sender, kind, recipient, position) in [
            (1, 10, "chat", 99_i64, 31),
            (1, 20, "user", 10, 32),
            (1, 10, "user", 20, 33),
            (1, 10, "user", 10, 34),
            (2, 10, "user", 20, 35),
            (2, 20, "user", 10, 36),
            (1, 99, "chat", 10, 37),
        ] {
            let mut new = NewMessageEntity::new(
                app,
                sender,
                "text".into(),
                kind.into(),
                position.to_string(),
            );
            new.target_id = Some(recipient.to_string());
            new.protocol_message_id = (position != 33).then_some(position);
            let row = repo.create(new).await.unwrap();
            let created = DateTime::<Utc>::from_timestamp(i64::from(position), 0).unwrap();
            session
                .query_unpaged(
                    "UPDATE protocol_messages SET created_at = ? WHERE id = ?",
                    (created, row.id),
                )
                .await
                .unwrap();
            if position == 33 {
                session
                    .query_unpaged(
                        "UPDATE protocol_messages SET metadata_json = ? WHERE id = ?",
                        (
                            serde_json::json!({"protocol_message_id": position}).to_string(),
                            row.id,
                        ),
                    )
                    .await
                    .unwrap();
            }
        }
        let rows = repo
            .find_recent_by_user_for_app(1, 10, 4)
            .await
            .unwrap()
            .expect("ScyllaDB scoped account window");
        let order = rows
            .iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>();
        assert_eq!(order, ["34", "33", "32", "31"]);
        assert!(rows.iter().all(|row| row.app_id == 1));
        assert_eq!(rows[1].protocol_message_id, None);
        assert_eq!(
            rows[1].metadata.as_ref().unwrap()["protocol_message_id"],
            33
        );
    }

    /// Confirms a recipient's other messages cannot displace either direction of a private dialog.
    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_recent_private_dialog_filters_both_directions_before_limit() {
        use mp_server::repository::{MessageRepository, NewMessageEntity};
        let Some(session) = session("private_head").await else {
            return;
        };
        let repo = ScyllaMessageRepository::new(Arc::clone(&session));
        for (app, sender, recipient, position) in [
            (1, 10, 20_i64, 31),
            (1, 20, 10, 32),
            (1, 99, 20, 33),
            (1, 99, 10, 34),
            (2, 20, 10, 35),
        ] {
            let mut new =
                NewMessageEntity::new(app, sender, "text".into(), "user".into(), "fixture".into());
            new.target_id = Some(recipient.to_string());
            new.protocol_message_id = Some(position);
            let row = repo.create(new).await.unwrap();
            let created = DateTime::<Utc>::from_timestamp(i64::from(position), 0).unwrap();
            session
                .query_unpaged(
                    "UPDATE protocol_messages SET created_at = ? WHERE id = ?",
                    (created, row.id),
                )
                .await
                .unwrap();
        }
        let tenant = Uuid::now_v7();
        for (limit, expected) in [(1, vec![Some(32)]), (2, vec![Some(32), Some(31)])] {
            let rows = repo
                .read_recent_private_dialog(tenant, 1, 10, 20, limit)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                rows.iter()
                    .map(|row| row.protocol_message_id)
                    .collect::<Vec<_>>(),
                expected
            );
        }
        assert!(repo
            .read_recent_private_dialog(tenant, 1, 10, 88, 1)
            .await
            .unwrap()
            .unwrap()
            .is_empty());
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_moderation_report_outbox_contract() {
        let Some(session) = session("mod_outbox").await else {
            return;
        };
        let repo = ScyllaModerationReportOutboxRepository::new(session);
        im_contract::moderation_report_outbox_is_atomic_idempotent_and_lease_safe_contract(&repo)
            .await;
    }

    #[cfg(feature = "im")]
    async fn endpoints(label: &str) -> Option<endpoint_contract::Repository> {
        let session = session(label).await?;
        Some(Arc::new(ScyllaDeviceTokenEndpointRepository::new(session)))
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_endpoint_lists_only_exact_owner_scope_contract() {
        let Some(repo) = endpoints("ep_owner").await else {
            return;
        };
        im_contract::endpoint_lists_only_endpoints_for_an_exact_owner_scope_contract(repo.as_ref())
            .await;
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_endpoint_key_version_lookup_is_tenant_app_scoped_contract() {
        let Some(repo) = endpoints("ep_kv").await else {
            return;
        };
        key_version_contract::key_version_lookup_is_tenant_app_scoped(repo, "parity-key-version")
            .await;
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_endpoint_register_is_idempotent_contract() {
        let Some(repo) = endpoints("ep_idem").await else {
            return;
        };
        endpoint_contract::register_is_idempotent_and_emits_one_outbox_intent(
            repo,
            "parity-idempotent",
        )
        .await;
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_endpoint_register_replaces_owner_set_and_rejects_stale_cas_contract() {
        let Some(repo) = endpoints("ep_replace").await else {
            return;
        };
        endpoint_contract::register_replaces_owner_set_and_rejects_stale_cas(
            repo,
            "parity-replace",
        )
        .await;
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_endpoint_unregister_removes_only_caller_contract() {
        let Some(repo) = endpoints("ep_remove").await else {
            return;
        };
        endpoint_contract::unregister_removes_only_caller_and_finalizes_endpoint(
            repo,
            "parity-remove",
        )
        .await;
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_endpoint_invalid_registration_has_no_side_effects_contract() {
        let Some(repo) = endpoints("ep_invalid").await else {
            return;
        };
        endpoint_contract::invalid_registration_has_zero_persistence_side_effects(
            repo,
            "parity-invalid",
        )
        .await;
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_endpoint_concurrent_registers_serialize_versions_contract() {
        let Some(repo) = endpoints("ep_conc").await else {
            return;
        };
        endpoint_contract::concurrent_registers_serialize_versions(repo, "parity-concurrent").await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_auth_refresh_session_crud_contract() {
        let Some(session) = session("refresh").await else {
            return;
        };
        auth_contract::auth_refresh_session_crud_contract(
            &ScyllaAuthRefreshSessionRepository::new(session),
        )
        .await;
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_policy_aggregate_revokes_only_expired_scopes_contract() {
        let Some(session) = session("policy_agg").await else {
            return;
        };
        let policies = ScyllaAuthorizationPolicyRepository::new(Arc::clone(&session));
        let sessions = ScyllaAuthRefreshSessionRepository::new(Arc::clone(&session));
        let outbox = ScyllaAuthSessionOutboxRepository::new(Arc::clone(&session));
        let backdate = backdate(session);
        auth_contract::policy_aggregate_revokes_only_expired_scopes_contract(
            &policies, &sessions, &outbox, &backdate,
        )
        .await;
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_policy_event_outbox_retry_contract() {
        let Some(session) = session("policy_evt").await else {
            return;
        };
        let policies = ScyllaAuthorizationPolicyRepository::new(Arc::clone(&session));
        let events = ScyllaAuthorizationPolicyEventOutboxRepository::new(session);
        auth_contract::policy_event_outbox_retry_is_fenced_and_scope_isolated_contract(
            &policies, &events,
        )
        .await;
    }

    #[cfg(feature = "im")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_policy_expiry_claim_contract() {
        let Some(session) = session("policy_exp").await else {
            return;
        };
        let policies = ScyllaAuthorizationPolicyRepository::new(Arc::clone(&session));
        let expiry = ScyllaAuthorizationPolicyExpiryRepository::new(Arc::clone(&session));
        let sessions = ScyllaAuthRefreshSessionRepository::new(Arc::clone(&session));
        let outbox = ScyllaAuthSessionOutboxRepository::new(Arc::clone(&session));
        let backdate = backdate(Arc::clone(&session));
        let reschedule = reschedule(session);
        auth_contract::policy_expiry_claims_once_and_recovers_stale_lease_contract(
            &policies,
            &expiry,
            &sessions,
            &outbox,
            &backdate,
            &reschedule,
        )
        .await;
    }
}
