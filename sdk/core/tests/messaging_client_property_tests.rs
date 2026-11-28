#![cfg(not(target_arch = "wasm32"))]
#![cfg(feature = "im")] // IM client test (f6 task 2.5: runs with `--features im`)

//! Property-Based Tests for Messaging Client API Exposure and Functionality
//!
//! This module contains property-based tests that validate the correctness
//! properties of the UnifiedMessagingClient implementation as specified in the
//! im-protocol-integration design document.

#[path = "support/wire2_api.rs"]
mod wire2_api;
#[path = "support/wire2_authentication.rs"]
mod wire2_authentication;
#[path = "support/wire2_delivery.rs"]
mod wire2_delivery;
#[path = "support/wire2_fixture.rs"]
mod wire2_fixture;

#[cfg(test)]
mod property_tests {
    use std::time::Duration;

    use im_protocol::client::ClientConfig;
    use mp_sdk_core::{
        errors::SdkError,
        im::{
            adapter::ProtocolClientRuntime,
            transport::manager::{TransportConfig, TransportManager},
        },
        platform_adapter::{
            create_platform_adapter, get_current_platform, is_transport_supported, PlatformConfig,
            PlatformType, TransportType,
        },
    };
    use proptest::prelude::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };

    use super::wire2_api::verify_public_messaging_api;
    use super::wire2_authentication::{verify_authentication, verify_device_management};
    use super::wire2_delivery::{reject_upgrades, verify_delivery};
    use super::wire2_fixture::fixture_wire_config;

    /// Confirms the native default on the generic transport using a real TCP peer.
    async fn verify_native_tcp_selection(payload: &[u8]) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_url = format!("tcp://{}", listener.local_addr().unwrap());
        let mut adapter = create_platform_adapter();
        let capabilities = adapter.get_capabilities();
        assert_eq!(get_current_platform(), PlatformType::Native);
        assert_eq!(capabilities.platform_type, PlatformType::Native);
        assert!(capabilities.supports_tcp && capabilities.supports_websocket);
        assert!(capabilities.supports_server && capabilities.supports_filesystem);
        assert_eq!(adapter.get_recommended_transport(), TransportType::Tcp);
        assert!(is_transport_supported(TransportType::Tcp));
        assert!(is_transport_supported(TransportType::WebSocket));
        adapter
            .initialize(PlatformConfig {
                server_url: server_url.clone(),
                ..Default::default()
            })
            .await
            .unwrap();

        let mut manager = TransportManager::new(TransportConfig {
            server_url,
            ..Default::default()
        })
        .await
        .unwrap();
        let echo = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut received = vec![0; payload.len()];
            stream.read_exact(&mut received).await.unwrap();
            assert_eq!(received, payload);
            stream.write_all(&received).await.unwrap();
        };
        let exchange = async {
            manager.connect().await.unwrap();
            assert_eq!(
                manager.get_current_transport().await,
                Some(TransportType::Tcp)
            );
            manager.send(payload).await.unwrap();
            let mut echoed = Vec::new();
            while echoed.len() < payload.len() {
                echoed.extend(manager.receive().await.unwrap());
            }
            assert_eq!(echoed, payload);
            manager.disconnect().await.unwrap();
        };
        tokio::join!(echo, exchange);
        adapter.cleanup().await.unwrap();
    }

    /// Confirms that a Wire2 WebSocket upgrade failure stays visible to the caller.
    async fn verify_wire2_upgrade_failure(device_key: [u8; 32]) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = TransportConfig {
            server_url: format!("ws://{}", listener.local_addr().unwrap()),
            preferred_transport: Some(TransportType::WebSocket),
            enable_fallback: true,
            max_retry_attempts: 1,
            connection_timeout_ms: 1000,
            ..Default::default()
        };
        let client_config = ClientConfig {
            wire: Some(fixture_wire_config(device_key)),
            ..Default::default()
        };
        let (result, ()) = tokio::join!(
            ProtocolClientRuntime::connect_with_client_config(
                config.clone(),
                client_config.clone()
            ),
            reject_upgrades(&listener, 1),
        );
        let err = result
            .err()
            .expect("failed WebSocket upgrade connected through TCP");
        assert!(
            matches!(&err, SdkError::Network(reason) if reason.contains("503")),
            "{err}"
        );

        config.preferred_transport = Some(TransportType::Tcp);
        let result = ProtocolClientRuntime::connect_with_client_config(config, client_config).await;
        assert!(matches!(result, Err(SdkError::Config(_))));
    }

    /// Strategy for generating valid user IDs
    fn user_id_strategy() -> impl Strategy<Value = i64> {
        1i64..=i64::MAX
    }

    /// Strategy for generating valid message content
    fn message_content_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9 .,!?]{1,500}").unwrap()
    }

    /// Strategy for generating valid credentials
    fn credentials_strategy() -> impl Strategy<Value = String> {
        prop::string::string_regex(r"[a-zA-Z0-9_]{1,50}").unwrap()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20))]

        /// Independently authenticated SDKs send PLAIN messages, observe live delivery and read history.
        #[test]
        fn property_api_exposure_and_functionality(
            messages in prop::collection::vec(message_content_strategy(), 2..=5),
            history_limit in 1i32..=6,
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                timeout(Duration::from_secs(8), verify_public_messaging_api(&messages, history_limit))
                    .await
                    .expect("loopback Wire2 messaging API timed out");
            });
        }

        /// Closing and reopening a channel keeps the device identity bound to its host key.
        #[test]
        fn property_device_management_api_consistency(
            user_id in user_id_strategy(),
            device_key in any::<[u8; 32]>(),
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                timeout(Duration::from_secs(5), verify_device_management(user_id, device_key))
                    .await
                    .expect("loopback Wire2 device management timed out");
            });
        }

        /// Credentials control account authentication and renewal on the device's Noise channel.
        #[test]
        fn property_authentication_api_integration(
            user_id in user_id_strategy(),
            device_key in any::<[u8; 32]>(),
            token_suffix in credentials_strategy(),
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                timeout(Duration::from_secs(5), verify_authentication(user_id, device_key, &token_suffix))
                    .await
                    .expect("loopback Wire2 authentication timed out");
            });
        }

        /// Native transport and authenticated Wire2 each select their configured carrier.
        #[test]
        fn property_platform_appropriate_transport_selection(
            device_key in any::<[u8; 32]>(),
            payload in message_content_strategy(),
        ) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                timeout(Duration::from_secs(10), async {
                    verify_native_tcp_selection(payload.as_bytes()).await;
                    verify_wire2_upgrade_failure(device_key).await;
                    verify_delivery(&[payload], &[], 0).await;
                })
                .await
                .expect("loopback transport checks timed out");
            });
        }
    }
}
