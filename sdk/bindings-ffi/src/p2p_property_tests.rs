use crate::p2p::{P2pChatService, P2pServerState};

#[test]
fn p2p_chat_service_starts_without_backend_endpoint() {
    let service = P2pChatService::new(-42, 7001, 1, Some("ios-demo".to_string()));

    assert_eq!(service.state(), P2pServerState::Stopped);
    service.start().expect("p2p service should start");

    assert_eq!(service.state(), P2pServerState::Running);
    let capability = service.capability();
    assert!(capability.relay_supported);
    assert!(!service.local_endpoint_ticket().is_empty());
    assert!(service.local_peer_json().contains("\"app_id\":-42"));

    service.stop().expect("p2p service should stop");
    assert_eq!(service.state(), P2pServerState::Stopped);
}

#[test]
fn p2p_chat_service_discovers_registered_peer_without_backend_endpoint() {
    let alice = P2pChatService::new(-42, 7001, 1, Some("alice".to_string()));
    let bob = P2pChatService::new(-42, 7002, 1, Some("bob".to_string()));

    alice.start().expect("alice p2p start");
    bob.start().expect("bob p2p start");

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

    alice.stop().expect("alice p2p stop");
    bob.stop().expect("bob p2p stop");
}

#[test]
fn p2p_chat_service_registers_discovery_peer_json_for_send_path() {
    let service = P2pChatService::new(-42, 7101, 1, Some("alice-json".to_string()));
    service.start().expect("p2p service start");

    service
        .register_discovery_peer_json(
            r#"{
              "app_id": -42,
              "account_id": 7102,
              "device_id": 2,
              "endpoint_id": "bob-json",
              "endpoint_ticket": "ticket-json",
              "relay_url": "",
              "direct_addrs": [],
              "web_relay_only": false,
              "device_name": "bob",
              "platform": "native"
            }"#
            .to_string(),
        )
        .expect("register discovery peer json");

    let ack = service
        .send_text_to_peer(
            7102,
            2,
            "hello json peer".to_string(),
            Some("ticket-json".to_string()),
        )
        .expect("send to registered json peer");
    assert!(ack.success);

    service.stop().expect("p2p service stop");
}

#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
#[test]
fn p2p_chat_service_exports_iroh_ticket_when_native_transport_feature_is_enabled() {
    let service = P2pChatService::new(-42, 7003, 1, Some("iroh-demo".to_string()));

    service.start().expect("p2p service should start");
    let ticket = service.local_endpoint_ticket();

    assert!(
        ticket.starts_with("mp-iroh-v1:"),
        "native p2p-iroh builds should expose a shareable iroh endpoint ticket, got {ticket}"
    );

    service.stop().expect("p2p service should stop");
}

#[cfg(not(all(feature = "p2p-iroh", not(target_arch = "wasm32"))))]
#[test]
fn p2p_chat_service_drains_mock_inbound_text_messages() {
    let alice = P2pChatService::new(-42, 7011, 1, Some("alice-drain".to_string()));
    let bob = P2pChatService::new(-42, 7012, 1, Some("bob-drain".to_string()));

    alice.start().expect("alice p2p start");
    bob.start().expect("bob p2p start");
    let bob_ticket = bob.local_endpoint_ticket();
    alice
        .register_peer_ticket(-42, 7012, 1, "bob-drain".to_string(), bob_ticket)
        .expect("register bob");
    alice
        .send_text_to_peer(7012, 1, "hello bob".to_string(), None)
        .expect("send text");

    let inbound = alice
        .drain_inbound_text_messages_json()
        .expect("drain inbound text");
    assert!(inbound.contains("hello bob"));
    assert!(inbound.contains("\"sender_account_id\":7011"));
    assert!(inbound.contains("\"target_account_id\":7012"));

    alice.stop().expect("alice p2p stop");
    bob.stop().expect("bob p2p stop");
}

#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
#[test]
fn p2p_chat_service_sends_and_receives_over_iroh_loopback() {
    let alice = P2pChatService::new(-42, 7021, 1, Some("alice-iroh".to_string()));
    let bob = P2pChatService::new(-42, 7022, 1, Some("bob-iroh".to_string()));

    alice.start().expect("alice p2p start");
    bob.start().expect("bob p2p start");
    let bob_ticket = bob.local_endpoint_ticket();
    assert!(bob_ticket.starts_with("mp-iroh-v1:"));

    alice
        .send_text_to_peer(7022, 1, "hello over iroh".to_string(), Some(bob_ticket))
        .expect("send text over iroh");

    let mut inbound = String::new();
    for _ in 0..20 {
        inbound = bob
            .drain_inbound_text_messages_json()
            .expect("drain bob inbound text");
        if inbound.contains("hello over iroh") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        inbound.contains("hello over iroh"),
        "bob inbound text: {inbound}"
    );
    assert!(inbound.contains("\"sender_account_id\":7021"));
    assert!(inbound.contains("\"target_account_id\":7022"));

    alice.stop().expect("alice p2p stop");
    bob.stop().expect("bob p2p stop");
}
