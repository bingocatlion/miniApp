#![cfg(feature = "server")]

//! Property Test for Task 25.4: Authenticated Device Query
//!
//! Feature: message-client-server, Property 39: Authenticated Device Query
//! Validates: Requirements 14.4
//!
//! For authenticated device query, verify all have non-null user_id

use mp_im_protocol::server::{DeviceContext, InMemoryServerStorage, MessageServer, ServerConfig};
use mp_im_protocol::transport::Connection;
use proptest::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;

// Mock connection for testing
struct MockConnection {
    id: String,
}

impl MockConnection {
    fn new(id: String) -> Self {
        Self { id }
    }
}

/// Test capture sink (records serialized wire2 messages).
impl mp_im_protocol::server::SecureSink for MockConnection {}

#[async_trait::async_trait]
impl Connection for MockConnection {
    async fn send(&mut self, _data: &[u8]) -> mp_im_protocol::error::ProtocolResult<()> {
        Ok(())
    }

    async fn receive(&mut self) -> mp_im_protocol::error::ProtocolResult<Vec<u8>> {
        Ok(vec![])
    }

    async fn close(&mut self) -> mp_im_protocol::error::ProtocolResult<()> {
        Ok(())
    }

    fn is_connected(&self) -> bool {
        true
    }

    fn connection_id(&self) -> String {
        self.id.clone()
    }

    fn remote_addr(&self) -> Option<String> {
        Some("127.0.0.1:8080".to_string())
    }
}

fn create_test_device_context(device_id: i64) -> DeviceContext {
    DeviceContext::new(
        device_id,
        MockConnection::new(format!("conn-{}", device_id)),
    )
}

fn register_device_with_user(
    server: &MessageServer<InMemoryServerStorage>,
    device_id: i64,
    user_id: Option<i64>,
) {
    let context = create_test_device_context(device_id);
    server.online_registry().register_device(context);

    if let Some(uid) = user_id {
        server
            .online_registry()
            .update_user_id(device_id, uid)
            .expect("device should exist when updating user_id");
    }
}

fn expected_state_from_pairs(pairs: &[(i64, Option<i64>)]) -> BTreeMap<i64, Option<i64>> {
    let mut state = BTreeMap::new();
    for (device_id, user_id_opt) in pairs {
        state.insert(*device_id, *user_id_opt);
    }
    state
}

proptest! {
    /// **Feature: message-client-server, Property 39: Authenticated Device Query**
    /// **Validates: Requirements 14.4**
    ///
    /// For any query for authenticated devices, all returned devices should have non-null user_id.
    /// This property verifies that when we query for authenticated devices, we only get devices
    /// that have been associated with a user (i.e., have completed the login process).
    #[test]
    fn prop_authenticated_device_query(
        authenticated_devices in prop::collection::vec(
            (1i64..1000i64, 1i64..1000i64), // (device_id, user_id) pairs
            1..10
        ),
        unauthenticated_devices in prop::collection::vec(
            1001i64..2000i64, // device_ids without user_id
            0..5
        ),
    ) {
        let storage = Arc::new(InMemoryServerStorage::new());
        let config = ServerConfig::default();
        let server = MessageServer::new(storage, config);

        let mut registrations: Vec<(i64, Option<i64>)> = Vec::new();

        // Register authenticated devices (with user_id)
        for (device_id, user_id) in &authenticated_devices {
            registrations.push((*device_id, Some(*user_id)));
            register_device_with_user(&server, *device_id, Some(*user_id));
        }

        // Register unauthenticated devices (without user_id)
        for device_id in &unauthenticated_devices {
            registrations.push((*device_id, None));
            register_device_with_user(&server, *device_id, None);
        }

        let expected_state = expected_state_from_pairs(&registrations);

        // Query all devices and filter for authenticated ones
        let authenticated_device_contexts = server.online_registry().get_authenticated_devices();

        // Check each unauthenticated device to ensure they're not included
        for (device_id, expected_user_id) in &expected_state {
            if expected_user_id.is_none() {
                if let Some(context) = server.online_registry().get_device_context(*device_id) {
                    prop_assert!(
                        context.user_id.is_none(),
                        "Unauthenticated device {} has user_id: {:?}",
                        device_id,
                        context.user_id
                    );
                }
            }
        }

        // **Core Property Validation: All authenticated devices have non-null user_id**
        for context in &authenticated_device_contexts {
            prop_assert!(
                context.user_id.is_some(),
                "Authenticated device {} should have non-null user_id, but got: {:?}",
                context.device_id,
                context.user_id
            );

            // Verify the user_id matches what we expect
            let expected_user_id = expected_state
                .get(&context.device_id)
                .copied()
                .flatten();

            if let Some(expected) = expected_user_id {
                prop_assert_eq!(
                    context.user_id,
                    Some(expected),
                    "Device {} user_id should match expected value",
                    context.device_id
                );
            }
        }

        // Verify the count matches our expectations
        prop_assert_eq!(
            authenticated_device_contexts.len(),
            expected_state.values().filter(|user_id_opt| user_id_opt.is_some()).count(),
            "Number of authenticated devices should match current authenticated device state"
        );

        // Additional verification: query by user_id and ensure consistency
        for (device_id, expected_user_id) in &expected_state {
            if let Some(user_id) = expected_user_id {
                let user_devices = server.online_registry().get_user_devices(*user_id);
                prop_assert!(
                    user_devices.contains(device_id),
                    "User {} should have device {} in their device list",
                    user_id,
                    device_id
                );
            }
        }

        // **Key Property Test: Query authenticated devices from registry API**
        let all_authenticated_devices = server.online_registry().get_authenticated_devices();

        // Verify all returned devices have non-null user_id (the core requirement)
        for device in &all_authenticated_devices {
            prop_assert!(
                device.user_id.is_some(),
                "Authenticated device query returned device {} with null user_id: {:?}",
                device.device_id,
                device.user_id
            );
        }

        // Verify no unauthenticated devices are included
        for device in &all_authenticated_devices {
            prop_assert!(
                !unauthenticated_devices.contains(&device.device_id),
                "Authenticated device query should not return unauthenticated device {}",
                device.device_id
            );
        }
    }

    /// **Feature: message-client-server, Property 39: Authenticated Device Query (Focused)**
    /// **Validates: Requirements 14.4**
    ///
    /// This test specifically focuses on the core requirement: when querying for authenticated
    /// devices, all returned devices must have non-null user_id values.
    #[test]
    fn prop_authenticated_device_query_focused(
        mixed_devices in prop::collection::vec(
            (1i64..1000i64, prop::option::of(1i64..1000i64)), // (device_id, Option<user_id>)
            1..20
        ),
    ) {
        let storage = Arc::new(InMemoryServerStorage::new());
        let config = ServerConfig::default();
        let server = MessageServer::new(storage, config);

        let expected_state = expected_state_from_pairs(&mixed_devices);

        // Register all devices (some authenticated, some not)
        for (device_id, user_id_opt) in &mixed_devices {
            register_device_with_user(&server, *device_id, *user_id_opt);
        }

        // **Core Test: Query for authenticated devices**
        let authenticated_devices = server.online_registry().get_authenticated_devices();

        // **Property Validation: All returned devices have non-null user_id**
        for device in &authenticated_devices {
            prop_assert!(
                device.user_id.is_some(),
                "Authenticated device query returned device {} with null user_id: {:?}",
                device.device_id,
                device.user_id
            );
        }

        // **Completeness Check: All authenticated devices are included**
        let expected_authenticated_count = expected_state
            .iter()
            .filter(|(_, user_id_opt)| user_id_opt.is_some())
            .count();

        prop_assert_eq!(
            authenticated_devices.len(),
            expected_authenticated_count,
            "Authenticated device query should return all authenticated devices"
        );

        // **Exclusion Check: No unauthenticated devices are included**
        let unauthenticated_device_ids: Vec<i64> = expected_state
            .iter()
            .filter(|(_, user_id_opt)| user_id_opt.is_none())
            .map(|(device_id, _)| *device_id)
            .collect();

        for device in &authenticated_devices {
            prop_assert!(
                !unauthenticated_device_ids.contains(&device.device_id),
                "Authenticated device query should not return unauthenticated device {}",
                device.device_id
            );
        }

        // **Consistency Check: Verify user_id values match expectations**
        for device in &authenticated_devices {
            let expected_user_id = expected_state
                .get(&device.device_id)
                .copied()
                .flatten();

            prop_assert_eq!(
                device.user_id,
                expected_user_id,
                "Device {} user_id should match expected value",
                device.device_id
            );
        }
    }
    #[test]
    fn prop_authenticated_device_query_edge_cases(
        scenario in prop::sample::select(vec!["empty", "all_unauth", "all_auth"]),
        device_count in 1usize..10usize,
    ) {
        let storage = Arc::new(InMemoryServerStorage::new());
        let config = ServerConfig::default();
        let server = MessageServer::new(storage, config);

        match scenario {
            "empty" => {
                // Empty registry - no devices registered
                // Query should return empty results
                prop_assert_eq!(server.online_registry().device_count(), 0);
                prop_assert_eq!(server.online_registry().user_count(), 0);
            }

            "all_unauth" => {
                // All devices are unauthenticated
                for i in 1..=device_count {
                    let device_id = i as i64;
                    register_device_with_user(&server, device_id, None);
                }

                // Verify all devices are unauthenticated
                for i in 1..=device_count {
                    let device_id = i as i64;
                    if let Some(context) = server.online_registry().get_device_context(device_id) {
                        prop_assert!(
                            context.user_id.is_none(),
                            "Device {} should be unauthenticated but has user_id: {:?}",
                            device_id,
                            context.user_id
                        );
                    }
                }

                // No users should be registered
                prop_assert_eq!(server.online_registry().user_count(), 0);
            }

            "all_auth" => {
                // All devices are authenticated
                for i in 1..=device_count {
                    let device_id = i as i64;
                    let user_id = (i * 100) as i64; // Unique user_id for each device
                    register_device_with_user(&server, device_id, Some(user_id));
                }

                // Verify all devices are authenticated
                for i in 1..=device_count {
                    let device_id = i as i64;
                    let expected_user_id = (i * 100) as i64;

                    if let Some(context) = server.online_registry().get_device_context(device_id) {
                        prop_assert!(
                            context.user_id.is_some(),
                            "Device {} should be authenticated but has user_id: {:?}",
                            device_id,
                            context.user_id
                        );

                        prop_assert_eq!(
                            context.user_id,
                            Some(expected_user_id),
                            "Device {} should have user_id {} but got: {:?}",
                            device_id,
                            expected_user_id,
                            context.user_id
                        );
                    }
                }

                // All users should be registered
                prop_assert_eq!(server.online_registry().user_count(), device_count);
            }

            _ => unreachable!(),
        }
    }
}
