//! End-to-end wire2 example: `MessageClient` ⇄ `MessageServer` over an in-memory bearer.
//!
//! 1. The server owns a static key (key manager); the client pins it.
//! 2. `client.start()` runs Noise XK (HS_INIT / HS_RESP / HS_FINISH); `MessageServer::handle_connection` answers.
//! 3. An RPC travels as an AEAD REQUEST record and comes back as RESPONSE.
//!
//! Replaces the retired ECDH + AES-IGE + MCAV walkthrough.
//!
//! Run: `cargo run -p im-protocol --features client,server --example complete_e2e_simple`

use async_trait::async_trait;
use mp_im_protocol::client::{
    ClientConfig, InMemoryClientStorage, InMemoryStateManager, MessageClient, ResponseCallback,
    WireClientConfig,
};
use mp_im_protocol::error::{ProtocolError, ProtocolResult};
use mp_im_protocol::protocol::{api_response, ApiError, ApiResponse};
use mp_im_protocol::rpc_context::RpcContext;
use mp_im_protocol::server::rpc::RpcHandler;
use mp_im_protocol::server::{
    InMemoryServerStorage, MessageServer, ServerConfig, ServerKeyManager,
};
use mp_im_protocol::transport::Connection;
use mp_im_protocol::wire2::keys::ServerKeySet;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// One end of an in-memory bearer (one frame per message).
struct Pipe {
    id: &'static str,
    tx: mpsc::UnboundedSender<Vec<u8>>,
    rx: mpsc::UnboundedReceiver<Vec<u8>>,
}

#[async_trait]
impl Connection for Pipe {
    async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
        self.tx
            .send(data.to_vec())
            .map_err(|_| ProtocolError::InternalError("closed".into()))
    }
    async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
        self.rx
            .recv()
            .await
            .ok_or_else(|| ProtocolError::InternalError("closed".into()))
    }
    async fn try_receive(&mut self) -> ProtocolResult<Option<Vec<u8>>> {
        Ok(self.rx.try_recv().ok())
    }
    async fn close(&mut self) -> ProtocolResult<()> {
        Ok(())
    }
    fn is_connected(&self) -> bool {
        true
    }
    fn connection_id(&self) -> String {
        self.id.into()
    }
    fn remote_addr(&self) -> Option<String> {
        None
    }
}

/// Public echo method (no login needed in this demo).
struct Echo;
impl RpcHandler for Echo {
    fn handle(&self, _ctx: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Ok(params.to_vec())
    }
    fn method_id(&self) -> i32 {
        42
    }
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Push sink registered for the device (pushes would be sealed by a `SealingConnection` in a real gateway).
struct DemoSink;
impl mp_im_protocol::server::SecureSink for DemoSink {}
#[async_trait]
impl Connection for DemoSink {
    async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
        println!("server: push of {} bytes", data.len());
        Ok(())
    }
    async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError("send-only".into()))
    }
    async fn close(&mut self) -> ProtocolResult<()> {
        Ok(())
    }
    fn is_connected(&self) -> bool {
        true
    }
    fn connection_id(&self) -> String {
        "server".into()
    }
    fn remote_addr(&self) -> Option<String> {
        None
    }
}

struct Print;
impl ResponseCallback for Print {
    fn on_success(&self, response: &ApiResponse) {
        if let Some(api_response::Result::Data(data)) = &response.result {
            println!("client: RESPONSE {:?}", String::from_utf8_lossy(data));
        }
    }
    fn on_error(&self, error: &ApiError) {
        println!("client: ERROR {} {}", error.code, error.message);
    }
    fn on_timeout(&self) {
        println!("client: timeout");
    }
}

#[tokio::main]
async fn main() -> ProtocolResult<()> {
    let (c2s_tx, c2s_rx) = mpsc::unbounded_channel();
    let (s2c_tx, s2c_rx) = mpsc::unbounded_channel();

    let keys = ServerKeyManager::new(ServerKeySet::single_active(
        [5u8; 32],
        mp_im_protocol::wire2::channel::now_us() - 1,
    ));
    let pinned = keys.pinned_key().expect("active key");
    let mut server = MessageServer::with_key_manager(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
        keys,
    );
    let mut checker = mp_im_protocol::server::DefaultAuthChecker::new();
    checker.add_public_method(42);
    *server.rpc_server_mut() =
        mp_im_protocol::server::RpcServer::with_auth_checker(Arc::new(checker));
    server.rpc_server_mut().register_handler(Box::new(Echo));
    // the device identity is bound to the device Noise static key
    let device_key = [6u8; 32];
    let device_id = mp_im_protocol::wire2::device_id_for_static_key(
        &mp_im_protocol::wire2::keys::x25519_public(&device_key),
    );
    server
        .register_device_connection(device_id, DemoSink)
        .await?;
    let server_task = tokio::spawn(async move {
        let mut bearer = Pipe {
            id: "server",
            tx: s2c_tx,
            rx: c2s_rx,
        };
        server.handle_connection(&mut bearer).await
    });

    let mut wire = WireClientConfig::new(pinned, "app_demo");
    wire.static_private_key = Some(device_key);
    let config = ClientConfig {
        wire: Some(wire),
        ..ClientConfig::default()
    };
    let client = Arc::new(MessageClient::new(
        Pipe {
            id: "client",
            tx: c2s_tx,
            rx: s2c_rx,
        },
        Arc::new(InMemoryClientStorage::new()),
        Arc::new(InMemoryStateManager::new()),
        config,
    ));
    client.start().await?;
    println!(
        "client: wire2 channel established, device_id={:?}",
        client.get_device_id()
    );

    let receiver = Arc::clone(&client);
    let loop_task = tokio::spawn(async move { receiver.receive_loop().await });
    client
        .send_request(42, b"hello over Noise XK".to_vec(), Some(Box::new(Print)))
        .await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    loop_task.abort();
    server_task.abort();
    Ok(())
}
