use mp_server::p2p::peer::{MemoryP2pPeerStore, P2pPeerRecord, P2pPeerService, P2pPeerStore};

fn peer(
    app_id: i64,
    account_id: i64,
    device_id: i64,
    endpoint_id: &str,
    updated_at: i64,
) -> P2pPeerRecord {
    P2pPeerRecord {
        app_id,
        account_id,
        device_id,
        endpoint_id: endpoint_id.to_string(),
        endpoint_ticket: format!("ticket-{endpoint_id}"),
        relay_url: "https://relay.example".to_string(),
        direct_addrs: vec!["127.0.0.1:12345".to_string()],
        device_name: format!("device-{device_id}"),
        platform: "ios".to_string(),
        updated_at,
        expires_at: updated_at + 1_000,
        web_relay_only: false,
    }
}

#[tokio::test]
async fn p2p_peer_memory_register_list_and_expire_are_app_scoped() {
    let store = MemoryP2pPeerStore::default();
    store
        .upsert_peer(peer(7, 42, 1002, "endpoint-b", 20))
        .await
        .expect("upsert second peer");
    store
        .upsert_peer(peer(7, 42, 1001, "endpoint-a", 10))
        .await
        .expect("upsert first peer");
    store
        .upsert_peer(peer(8, 42, 1001, "endpoint-other-app", 30))
        .await
        .expect("upsert other app peer");

    let listed = store.list_peers(7, 42, 100).await.expect("list live peers");

    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].device_id, 1001);
    assert_eq!(listed[1].device_id, 1002);

    store
        .upsert_peer(peer(7, 42, 1001, "endpoint-a-new", 40))
        .await
        .expect("replace first peer");
    let replaced = store
        .get_peer(7, 42, 1001, 50)
        .await
        .expect("get replaced peer")
        .expect("peer exists");
    assert_eq!(replaced.endpoint_id, "endpoint-a-new");

    let expired = store
        .list_peers(7, 42, 2_000)
        .await
        .expect("list expired peers");
    assert!(expired.is_empty());

    let other_app = store
        .list_peers(8, 42, 100)
        .await
        .expect("list other app peers");
    assert_eq!(other_app.len(), 1);
}

#[tokio::test]
async fn p2p_peer_memory_rejects_invalid_scope_and_endpoint() {
    let store = MemoryP2pPeerStore::default();
    let err = store
        .upsert_peer(peer(7, 0, 1001, "endpoint-a", 10))
        .await
        .expect_err("zero account should fail");
    assert_eq!(
        err.to_string(),
        "invalid peer record: account_id must be positive"
    );

    let mut invalid = peer(7, 42, 1001, "", 10);
    invalid.endpoint_ticket.clear();
    let err = store
        .upsert_peer(invalid)
        .await
        .expect_err("empty endpoint should fail");
    assert!(err.to_string().contains("endpoint"));
}

#[tokio::test]
async fn p2p_peer_service_registers_with_ttl_and_unregisters_exact_endpoint() {
    let store = MemoryP2pPeerStore::default();
    let service = P2pPeerService::new(store);

    let registered = service
        .register_peer(peer(7, 42, 1001, "endpoint-a", 10_000), 30)
        .await
        .expect("register peer with ttl");
    assert_eq!(registered.expires_at, 40_000);

    let online = service
        .list_online_peers(7, 42, 20_000)
        .await
        .expect("list online peers");
    assert_eq!(online, vec![registered.clone()]);

    assert!(
        !service
            .unregister_peer(7, 42, 1001, "stale-endpoint")
            .await
            .expect("stale unregister is ignored"),
        "a stale endpoint id must not unregister the current peer"
    );
    assert!(service
        .get_online_peer(7, 42, 1001, 20_000)
        .await
        .expect("get online peer")
        .is_some());

    assert!(
        service
            .unregister_peer(7, 42, 1001, "endpoint-a")
            .await
            .expect("unregister current endpoint"),
        "current endpoint should be removed"
    );
    assert!(service
        .get_online_peer(7, 42, 1001, 20_000)
        .await
        .expect("get removed peer")
        .is_none());
}

#[tokio::test]
async fn p2p_peer_service_rejects_invalid_ttl() {
    let service = P2pPeerService::new(MemoryP2pPeerStore::default());

    let err = service
        .register_peer(peer(7, 42, 1001, "endpoint-a", 10_000), 0)
        .await
        .expect_err("zero ttl should fail");

    assert_eq!(
        err.to_string(),
        "invalid peer record: ttl_seconds must be positive"
    );
}
