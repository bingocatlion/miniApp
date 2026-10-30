//! ADR-0022 O-5: when the Scylla backend is selected, ProtocolServer must start the durable
//! authorization-policy repair worker with its other lifecycle workers and stop it on shutdown.
//! Before O-5 the dispatcher was migrated but never constructed (dead code with the feature on).
//!
//! Needs SCYLLA_CONTACT_POINTS + SCYLLA_KEYSPACE (scripts/migrate/test-env.sh with AB_TEST_ENV_SCYLLA=1);
//! skips without them unless PROTOCOL_SERVER_SCYLLA_REQUIRED=1 (set by scripts/migrate/run-scylla-tests.sh).
#![cfg(feature = "scylla-backend")]

use std::sync::Arc;

use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
use mp_server::repository::scylla_impl::ScyllaAuthorizationPolicyRepository;
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;

/// Live session on the preprovisioned test keyspace, or None to skip.
async fn scylla_session() -> Option<Arc<Session>> {
    let required = std::env::var("PROTOCOL_SERVER_SCYLLA_REQUIRED").as_deref() == Ok("1");
    let (Ok(points), Ok(keyspace)) = (
        std::env::var("SCYLLA_CONTACT_POINTS"),
        std::env::var("SCYLLA_KEYSPACE"),
    ) else {
        assert!(
            !required,
            "SCYLLA_CONTACT_POINTS/SCYLLA_KEYSPACE are required"
        );
        eprintln!("skip: SCYLLA_CONTACT_POINTS/SCYLLA_KEYSPACE not set");
        return None;
    };
    let nodes: Vec<&str> = points.split(',').collect();
    Some(Arc::new(
        SessionBuilder::new()
            .known_nodes(&nodes)
            .use_keyspace(&keyspace, true)
            .build()
            .await
            .expect("connect Scylla test keyspace"),
    ))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_authorization_policy_repair_worker_follows_server_lifecycle() {
    let Some(session) = scylla_session().await else {
        return;
    };
    // In-memory protocol storage: this test is about lifecycle wiring, not im-protocol persistence.
    std::env::set_var("PROTOCOL_STORAGE_BACKEND", "memory");
    std::env::set_var("SCYLLA_AUTHORIZATION_POLICY_REPAIR_POLL_INTERVAL_MS", "50");
    let mut server = ProtocolServer::new(ProtocolServerConfig::default())
        .await
        .expect("create protocol server");
    assert!(!server.scylla_authorization_policy_repair_worker_started());

    server.set_scylla_authorization_policy_repair_repository(Arc::new(
        ScyllaAuthorizationPolicyRepository::new(session),
    ));
    assert!(
        !server.scylla_authorization_policy_repair_worker_started(),
        "configuring the repository must not start the worker before the server starts"
    );

    server.start_shared().await.expect("start protocol server");
    assert!(
        server.scylla_authorization_policy_repair_worker_started(),
        "Scylla repair worker must start with the server's lifecycle workers"
    );
    // A second start attempt is rejected and must not spawn a duplicate worker.
    assert!(server.start_shared().await.is_err());
    assert!(server.scylla_authorization_policy_repair_worker_started());

    server.stop().await.expect("stop protocol server");
    assert!(
        !server.scylla_authorization_policy_repair_worker_started(),
        "stop() must reset the worker state so a restart can respawn it"
    );
}
