use crate::p2p_discovery::P2pDiscoveryService;

#[test]
fn p2p_discovery_service_exposes_local_advertisement_json() {
    let service = P2pDiscoveryService::new_for_test(-42, 7001, 1, Some("ios-demo".to_string()));

    let local = service
        .local_advertisement_json()
        .expect("local advertisement json");

    assert!(local.contains("\"app_id\":-42"));
    assert!(local.contains("\"account_id\":7001"));
    assert!(local.contains("\"device_id\":1"));
    assert!(local.contains("\"lan_discovery_supported\":true"));
}

/// A Swift/Kotlin host may already drive the binding from its own executor.
#[tokio::test]
async fn p2p_discovery_service_starts_stops_lists_peers_and_drains_updates() {
    let service = P2pDiscoveryService::new_for_test(-42, 7001, 1, Some("alice".to_string()));

    service.start().await.expect("start discovery");
    service.inject_test_peer(-42, 7002, 1, "ticket-bob");

    let peers = service
        .discovered_peers_json()
        .await
        .expect("discovered peers");
    assert!(peers.contains("\"account_id\":7002"));
    assert!(peers.contains("\"endpoint_ticket\":\"ticket-bob\""));

    let (updates, concurrent_drain) =
        tokio::join!(service.drain_updates_json(), service.drain_updates_json());
    let updates = updates.expect("drain updates");
    assert_eq!(concurrent_drain.expect("concurrent drain"), "[]");
    assert!(updates.contains("\"kind\":\"p2p.peer_discovered\""));
    let update_values: serde_json::Value =
        serde_json::from_str(&updates).expect("updates json array");
    let payload_json = update_values[0]["payload_json"]
        .as_str()
        .expect("payload_json string");
    let payload: serde_json::Value =
        serde_json::from_str(payload_json).expect("update payload json");
    assert_eq!(payload["origin"], "sdk_local");

    let drained_again = service
        .drain_updates_json()
        .await
        .expect("drain updates again");
    assert_eq!(drained_again, "[]");

    service.stop().await.expect("stop discovery");
    service.stop().await.expect("stop discovery idempotent");
}
