//! 客户端跨平台兼容性测试
//!
//! 验证IM-protocol客户端功能在WASM和Native平台上的兼容性

use async_trait::async_trait;
use mp_im_protocol::{
    client::{
        ClientConfig, ClientStorage, InMemoryClientStorage, InMemoryStateManager, MessageClient,
    },
    error::ProtocolResult,
    transport::connection::Connection,
    wire2::{
        control::{ClientAuth, ClientOffer},
        keys::{x25519_public, PinnedServerKey, ServerKeySet},
        noise::RekeyPolicy,
        session::DefaultAcceptPolicy,
        ClientEndpoint, ClientHandshakeConfig, Fields, ServerEndpoint, ServerEvent, TransportKind,
        WireMessage,
    },
};
use std::sync::Arc;

/// 模拟连接实现，用于测试
pub struct MockConnection {
    id: String,
    connected: bool,
}

impl MockConnection {
    pub fn new(id: String) -> Self {
        Self {
            id,
            connected: true,
        }
    }
}

#[async_trait]
impl Connection for MockConnection {
    async fn send(&mut self, _data: &[u8]) -> ProtocolResult<()> {
        if !self.connected {
            return Err(mp_im_protocol::ProtocolError::InternalError(
                "Connection closed".to_string(),
            ));
        }
        Ok(())
    }

    async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
        if !self.connected {
            return Err(mp_im_protocol::ProtocolError::InternalError(
                "Connection closed".to_string(),
            ));
        }
        Ok(vec![])
    }

    async fn close(&mut self) -> ProtocolResult<()> {
        self.connected = false;
        Ok(())
    }

    fn is_connected(&self) -> bool {
        self.connected
    }

    fn connection_id(&self) -> String {
        self.id.clone()
    }

    fn remote_addr(&self) -> Option<String> {
        Some("127.0.0.1:8080".to_string())
    }
}

/// wire2 handshake + AEAD record round trip (sans-IO, runs on native and wasm32)
async fn test_wire2_session() -> ProtocolResult<()> {
    println!("🔐 Testing wire2 (Noise_XK_25519_ChaChaPoly_SHA256)...");
    let server_key = [7u8; 32];
    let now = mp_im_protocol::wire2::channel::now_us();
    let keys = Arc::new(ServerKeySet::single_active(server_key, now - 1));
    let mut server = ServerEndpoint::new(
        keys,
        Arc::new(DefaultAcceptPolicy::default()),
        TransportKind::Wss,
        RekeyPolicy::default(),
    );
    let config = ClientHandshakeConfig {
        server_key: PinnedServerKey::from_public(x25519_public(&server_key)),
        app_ref: "app_demo".to_string(),
        client_build: "client_platform_test".to_string(),
        transport: TransportKind::Wss,
        client_static_private: [9u8; 32],
        offer: ClientOffer::default(),
        rekey: RekeyPolicy::default(),
    };
    let (mut client, init) = ClientEndpoint::connect(config, ClientAuth::default())?;
    let (_, resp) = server
        .on_frame(&init, now)
        .map_err(mp_im_protocol::ProtocolError::from)?;
    let (_, finish) = client.on_frame(&resp[0])?;
    let (event, _) = server
        .on_frame(&finish[0], now)
        .map_err(mp_im_protocol::ProtocolError::from)?;
    let ServerEvent::Established {
        session, device_id, ..
    } = event
    else {
        return Err(mp_im_protocol::ProtocolError::HandshakeFailed(
            "not established".to_string(),
        ));
    };
    println!("  ✅ Handshake complete, device_id={device_id}");
    let ping = WireMessage::new(
        Fields::Ping {
            ping_id: 1,
            sent_at_us: now,
        },
        Vec::new(),
    );
    let frames = client.session().expect("client session").seal(&ping)?;
    let opened = session.open(&frames[0])?;
    println!(
        "  ✅ RECORD opened by the server; PONG frames: {}",
        opened.outbound.len()
    );
    Ok(())
}

/// 测试客户端存储跨平台兼容性
async fn test_client_storage() -> ProtocolResult<()> {
    println!("💾 Testing Client Storage...");

    let storage = Arc::new(InMemoryClientStorage::new());

    // 测试会话密钥存储 (storage API; wire2 never persists traffic keys)
    let session_key = mp_im_protocol::client::SessionKey::new([42u8; 32], i64::MAX);
    storage.store_session_key(1, session_key.clone()).await?;
    println!("  ✅ Session key stored successfully");

    // 测试会话密钥检索
    let retrieved = storage.get_session_key(1).await?;
    if let Some(key) = retrieved {
        if key.symmetric_key == session_key.symmetric_key {
            println!("  ✅ Session key retrieved successfully");
        } else {
            return Err(mp_im_protocol::ProtocolError::InternalError(
                "Session key mismatch".to_string(),
            ));
        }
    } else {
        return Err(mp_im_protocol::ProtocolError::InternalError(
            "Session key not found".to_string(),
        ));
    }

    Ok(())
}

/// 测试MessageClient跨平台兼容性
async fn test_message_client() -> ProtocolResult<()> {
    println!("📱 Testing MessageClient...");

    let connection = MockConnection::new("test-connection".to_string());
    let storage = Arc::new(InMemoryClientStorage::new());
    let state_manager = Arc::new(InMemoryStateManager::new());
    let config = ClientConfig::default();

    let client = MessageClient::new(connection, storage, state_manager, config);

    // 测试配置访问
    let ping_interval = client.config().ping_interval;
    println!(
        "  ✅ Client configuration accessible, ping_interval: {:?}",
        ping_interval
    );

    // 测试连接状态
    let state = client.get_connection_state();
    println!("  ✅ Connection state accessible: {:?}", state);

    Ok(())
}

/// 主测试函数
async fn run_platform_tests() -> ProtocolResult<()> {
    println!("🚀 IM-Protocol Client Platform Compatibility Test");
    println!("================================================");

    #[cfg(target_arch = "wasm32")]
    println!("Platform: WASM");

    #[cfg(not(target_arch = "wasm32"))]
    println!("Platform: Native");

    println!();

    // 运行所有测试
    test_wire2_session().await?;
    println!();

    test_client_storage().await?;
    println!();

    test_message_client().await?;
    println!();

    println!("🎉 All platform compatibility tests passed!");
    Ok(())
}

// Native平台主函数
#[cfg(not(target_arch = "wasm32"))]
#[tokio::main]
async fn main() -> ProtocolResult<()> {
    run_platform_tests().await
}

// WASM平台主函数
#[cfg(target_arch = "wasm32")]
fn main() {
    console_error_panic_hook::set_once();
    wasm_bindgen_futures::spawn_local(async {
        if let Err(e) = run_platform_tests().await {
            web_sys::console::error_1(&format!("Test failed: {}", e).into());
        }
    });
}
