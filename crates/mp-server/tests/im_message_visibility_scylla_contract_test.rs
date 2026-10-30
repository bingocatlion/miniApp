//! S4-C14 (P2-IM, user decision 2026-10-27): ScyllaDB counterpart of per-user message hiding ("delete for me").
//! Same contract as the PostgreSQL test `im_alignment_repository_postgres_contract_test::c14_*` (hide count,
//! idempotency, per-user isolation, unhide), on the preprovisioned keyspace (CQL migration 2026-10-27-000035).
#![cfg(feature = "scylla-backend")]

use mp_server::repository::scylla_impl::ScyllaMessageVisibilityRepository;
use mp_server::repository::{MessageVisibilityRepository, RepositoryError};
use scylla::client::session_builder::SessionBuilder;
use std::env;
use std::sync::Arc;
use uuid::Uuid;

async fn repository() -> ScyllaMessageVisibilityRepository {
    let points = env::var("SCYLLA_CONTACT_POINTS").expect("requires SCYLLA_CONTACT_POINTS");
    let keyspace = env::var("SCYLLA_KEYSPACE").expect("requires SCYLLA_KEYSPACE");
    let nodes = points.split(',').collect::<Vec<_>>();
    let session = SessionBuilder::new()
        .known_nodes(&nodes)
        .use_keyspace(&keyspace, true)
        .build()
        .await
        .expect("live preprovisioned keyspace");
    ScyllaMessageVisibilityRepository::new(Arc::new(session))
}

#[tokio::test]
async fn scylla_hiding_messages_for_one_user_leaves_them_for_everyone_else() {
    let hide = repository().await;
    let app_id = 1_400 + (Uuid::now_v7().as_u128() % 100_000) as i64;
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());

    assert_eq!(
        hide.hide_messages_for_user(app_id, 12, vec![a, a])
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        hide.hide_messages_for_user(app_id, 12, vec![a])
            .await
            .unwrap(),
        0,
        "idempotent"
    );
    assert_eq!(
        hide.hidden_message_ids(app_id, 12, vec![a, b])
            .await
            .unwrap(),
        vec![a]
    );
    assert!(
        hide.hidden_message_ids(app_id, 11, vec![a, b])
            .await
            .unwrap()
            .is_empty(),
        "other users unaffected"
    );
    assert_eq!(
        hide.unhide_messages_for_user(app_id, 12, vec![a])
            .await
            .unwrap(),
        1
    );
    assert!(hide
        .hidden_message_ids(app_id, 12, vec![a])
        .await
        .unwrap()
        .is_empty());
    assert!(matches!(
        hide.hide_messages_for_user(app_id, 0, vec![a]).await,
        Err(RepositoryError::Validation(_))
    ));
}
