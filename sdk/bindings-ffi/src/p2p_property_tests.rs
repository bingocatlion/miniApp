use crate::p2p::{P2pChatService, P2pServerState};

/// A native caller may already be running on an asynchronous host.
#[tokio::test]
async fn p2p_chat_service_starts_without_backend_endpoint() {
    let service = P2pChatService::new(-42, 7001, 1, Some("ios-demo".to_string()));

    assert_eq!(service.state(), P2pServerState::Stopped);
    service.start().await.expect("p2p service should start");

    assert_eq!(service.state(), P2pServerState::Running);
    let capability = service.capability();
    assert!(capability.relay_supported);
    assert!(!service.local_endpoint_ticket().is_empty());
    assert!(service.local_peer_json().contains("\"app_id\":-42"));

    service.stop().await.expect("p2p service should stop");
    assert_eq!(service.state(), P2pServerState::Stopped);

    let (started, stopped) = tokio::join!(service.start(), service.stop());
    started.expect("start before queued stop");
    stopped.expect("queued stop");
    assert_eq!(service.state(), P2pServerState::Stopped);
}

#[tokio::test]
async fn p2p_chat_service_discovers_registered_peer_without_backend_endpoint() {
    let alice = P2pChatService::new(-42, 7001, 1, Some("alice".to_string()));
    let bob = P2pChatService::new(-42, 7002, 1, Some("bob".to_string()));

    alice.start().await.expect("alice p2p start");
    bob.start().await.expect("bob p2p start");

    alice
        .advertise_local_peer("demo-room".to_string())
        .expect("alice advertise");
    bob.advertise_local_peer("demo-room".to_string())
        .expect("bob advertise");

    let peers_json = alice
        .discover_peers_json("demo-room".to_string(), 7002)
        .expect("discover bob");
    assert!(peers_json.contains("\"account_id\":7002"));
    assert!(!peers_json.contains("\"account_id\":7001"));

    alice.stop().await.expect("alice p2p stop");
    bob.stop().await.expect("bob p2p stop");
}

#[tokio::test]
async fn p2p_chat_service_registers_discovery_peer_json_for_send_path() {
    let service = P2pChatService::new(-42, 7101, 1, Some("alice-json".to_string()));
    let peer = P2pChatService::new(-42, 7102, 2, Some("bob-json".to_string()));
    service.start().await.expect("p2p service start");
    peer.start().await.expect("p2p peer start");

    service
        .register_discovery_peer_json(peer.local_peer_json())
        .await
        .expect("register discovery peer json");

    let ack = service
        .send_text_to_peer(
            7102,
            2,
            "hello json peer".to_string(),
            Some(peer.local_endpoint_ticket()),
        )
        .await
        .expect("send to registered json peer");
    assert!(ack.success);

    service.stop().await.expect("p2p service stop");
    peer.stop().await.expect("p2p peer stop");
}

#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
#[tokio::test]
async fn p2p_chat_service_exports_iroh_ticket_when_native_transport_feature_is_enabled() {
    let service = P2pChatService::new(-42, 7003, 1, Some("iroh-demo".to_string()));

    service.start().await.expect("p2p service should start");
    let ticket = service.local_endpoint_ticket();

    assert!(
        ticket.starts_with("mp-iroh-v1:"),
        "native p2p-iroh builds should expose a shareable iroh endpoint ticket, got {ticket}"
    );

    service.stop().await.expect("p2p service should stop");
}

#[cfg(not(all(feature = "p2p-iroh", not(target_arch = "wasm32"))))]
#[tokio::test]
async fn p2p_chat_service_drains_mock_inbound_text_messages() {
    let alice = P2pChatService::new(-42, 7011, 1, Some("alice-drain".to_string()));
    let bob = P2pChatService::new(-42, 7012, 1, Some("bob-drain".to_string()));

    alice.start().await.expect("alice p2p start");
    bob.start().await.expect("bob p2p start");
    let bob_ticket = bob.local_endpoint_ticket();
    alice
        .register_peer_ticket(-42, 7012, 1, "bob-drain".to_string(), bob_ticket)
        .await
        .expect("register bob");
    alice
        .send_text_to_peer(7012, 1, "hello bob".to_string(), None)
        .await
        .expect("send text");

    let (inbound, concurrent_drain) = tokio::join!(
        alice.drain_inbound_text_messages_json(),
        alice.drain_inbound_text_messages_json(),
    );
    let inbound = inbound.expect("drain inbound text");
    assert_eq!(concurrent_drain.expect("concurrent inbox read"), "[]");
    assert!(inbound.contains("hello bob"));
    assert!(inbound.contains("\"sender_account_id\":7011"));
    assert!(inbound.contains("\"target_account_id\":7012"));

    alice.stop().await.expect("alice p2p stop");
    bob.stop().await.expect("bob p2p stop");
}

#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
#[tokio::test]
async fn p2p_chat_service_sends_and_receives_over_iroh_loopback() {
    let alice = P2pChatService::new(-42, 7021, 1, Some("alice-iroh".to_string()));
    let bob = P2pChatService::new(-42, 7022, 1, Some("bob-iroh".to_string()));

    alice.start().await.expect("alice p2p start");
    bob.start().await.expect("bob p2p start");
    let bob_ticket = bob.local_endpoint_ticket();
    assert!(bob_ticket.starts_with("mp-iroh-v1:"));

    alice
        .send_text_to_peer(7022, 1, "hello over iroh".to_string(), Some(bob_ticket))
        .await
        .expect("send text over iroh");

    let mut inbound = String::new();
    for _ in 0..20 {
        inbound = bob
            .drain_inbound_text_messages_json()
            .await
            .expect("drain bob inbound text");
        if inbound.contains("hello over iroh") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        inbound.contains("hello over iroh"),
        "bob inbound text: {inbound}"
    );
    assert!(inbound.contains("\"sender_account_id\":7021"));
    assert!(inbound.contains("\"target_account_id\":7022"));

    alice.stop().await.expect("alice p2p stop");
    bob.stop().await.expect("bob p2p stop");
}
