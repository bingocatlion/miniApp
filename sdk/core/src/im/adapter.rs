use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Weak,
};
use std::time::Duration as StdDuration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
use std::{future::Future, pin::Pin};
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use async_trait::async_trait;
use tokio::sync::{mpsc, watch, Mutex, Notify};
use tokio_util::sync::CancellationToken;

use im_protocol::client::message_client::WireResumeState;
use im_protocol::client::{
    ClientConfig, EnvelopePushHandler, InMemoryClientStorage, InMemoryStateManager, MessageClient,
    UpdateHandler,
};
use im_protocol::client::{ConnectionState as WireState, ConnectionStateHandler};
use im_protocol::file_transfer_methods::is_file_transfer_rpc_method_id;
use im_protocol::protocol::{
    api_response, uk_update, ApiError, ApiInvokeModeValue, ApiRequest, ApiResponse,
    InitConnectionRequest, UkUpdates,
};
use im_protocol::transport::Connection;
use im_protocol::wire2::{
    control::MESSAGE_ENVELOPE_V2, Fields, SessionHandle, TransportKind, WireMessage,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;

use super::group::SessionRpcTransport;
use super::sync::update_state::{attach_state_sync_handler, UpdateStateMachine};
use super::sync::updates::types::{extract_update_list, realtime_typing_push};
use super::transport::{
    manager::{TransportConfig, TransportManager, TransportState},
    wire2::EnvelopeSyncScope,
};
use crate::config::FileTransferConnectionConfig;
use crate::errors::{Result, SdkError};
#[cfg(target_arch = "wasm32")]
use crate::lock::Mutex as ParkingMutex;
use crate::platform_adapter::TransportType;
#[cfg(not(target_arch = "wasm32"))]
use parking_lot::Mutex as ParkingMutex;

/// Update handler that buffers all inbound UkUpdates for upper-layer polling.
struct ReceivedUpdatesHandler {
    queue: Arc<ParkingMutex<VecDeque<UkUpdates>>>,
}

impl ReceivedUpdatesHandler {
    fn new(queue: Arc<ParkingMutex<VecDeque<UkUpdates>>>) -> Self {
        Self { queue }
    }
}

impl UpdateHandler for ReceivedUpdatesHandler {
    fn handle(&self, updates: &UkUpdates) -> ProtocolResult<()> {
        let mut queue = self.queue.lock();
        queue.push_back(updates.clone());

        // Keep a bounded queue to prevent unbounded memory growth when polling is delayed.
        const MAX_BUFFERED_UPDATES: usize = 4096;
        while queue.len() > MAX_BUFFERED_UPDATES {
            queue.pop_front();
        }

        #[cfg(target_arch = "wasm32")]
        {
            let update_kind = match updates.kind.as_ref() {
                Some(im_protocol::protocol::uk_updates::Kind::UpdatesTooLong(_)) => {
                    "updates_too_long"
                }
                Some(im_protocol::protocol::uk_updates::Kind::UpdateShortMessage(_)) => {
                    "update_short_message"
                }
                Some(im_protocol::protocol::uk_updates::Kind::UpdateShortChatMessage(_)) => {
                    "update_short_chat_message"
                }
                Some(im_protocol::protocol::uk_updates::Kind::UpdateShort(_)) => "update_short",
                Some(im_protocol::protocol::uk_updates::Kind::UpdatesCombined(_)) => {
                    "updates_combined"
                }
                Some(im_protocol::protocol::uk_updates::Kind::Updates(_)) => "updates",
                Some(im_protocol::protocol::uk_updates::Kind::UpdateShortSentMessage(_)) => {
                    "update_short_sent_message"
                }
                None => "none",
            };
            tracing::info!(
                target: "sdk.im_protocol_adapter",
                queue_len = queue.len(),
                update_kind = %update_kind,
                "received updates buffered"
            );
        }

        Ok(())
    }
}

/// Adapter that exposes TransportManager as an im-protocol Connection.
pub struct TransportManagerConnection {
    manager: Arc<Mutex<TransportManager>>,
    connected: Arc<AtomicBool>,
    connection_id: String,
    remote_addr: Option<String>,
}

impl TransportManagerConnection {
    pub fn new(
        manager: Arc<Mutex<TransportManager>>,
        connection_id: String,
        remote_addr: Option<String>,
    ) -> Self {
        Self {
            manager,
            connected: Arc::new(AtomicBool::new(true)),
            connection_id,
            remote_addr,
        }
    }

    pub fn set_connected(&self, connected: bool) {
        self.connected.store(connected, Ordering::SeqCst);
    }
}

#[async_trait]
impl Connection for TransportManagerConnection {
    async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
        #[cfg(target_arch = "wasm32")]
        tracing::info!("tmc.send start bytes={}", data.len());
        let mut manager = self.manager.lock().await;
        #[cfg(target_arch = "wasm32")]
        tracing::info!("tmc.send got manager lock");
        manager
            .send(data)
            .await
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        Ok(())
    }

    async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
        let mut manager = self.manager.lock().await;
        #[cfg(target_arch = "wasm32")]
        tracing::info!("tmc.receive got manager lock");
        match manager.receive().await {
            Ok(data) => Ok(data),
            Err(e) => {
                self.connected.store(false, Ordering::SeqCst);
                Err(ProtocolError::InternalError(e.to_string()))
            }
        }
    }

    async fn try_receive(&mut self) -> ProtocolResult<Option<Vec<u8>>> {
        let mut manager = self.manager.lock().await;
        #[cfg(target_arch = "wasm32")]
        tracing::debug!("tmc.try_receive got manager lock");
        match manager.try_receive().await {
            Ok(data) => Ok(data),
            Err(e) => {
                self.connected.store(false, Ordering::SeqCst);
                Err(ProtocolError::InternalError(e.to_string()))
            }
        }
    }

    async fn close(&mut self) -> ProtocolResult<()> {
        let mut manager = self.manager.lock().await;
        #[cfg(target_arch = "wasm32")]
        tracing::info!("tmc.close got manager lock");
        manager
            .disconnect()
            .await
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        self.connected.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    fn connection_id(&self) -> String {
        self.connection_id.clone()
    }

    fn remote_addr(&self) -> Option<String> {
        self.remote_addr.clone()
    }
}

/// Runtime wrapper around im-protocol MessageClient with UpdateStateMachine attached.
#[derive(Clone)]
pub struct ProtocolClientRuntime {
    client:
        Arc<MessageClient<TransportManagerConnection, InMemoryClientStorage, InMemoryStateManager>>,
    update_state: Arc<ParkingMutex<UpdateStateMachine>>,
    received_updates: Arc<ParkingMutex<VecDeque<UkUpdates>>>,
    transport_manager: Arc<Mutex<TransportManager>>,
    account_wakeup_handler: watch::Sender<Option<Weak<dyn AccountWakeupHandler>>>,
    account_catch_up: Arc<Notify>,
    account_send_queue: watch::Sender<Option<Weak<dyn AccountSendQueue>>>,
    dialog_snapshot_wakeup: Arc<Notify>,
    inbox_confirmation_wakeup: Arc<Notify>,
    inbox_gap_wakeup: Arc<Notify>,
    envelope_pushes: Arc<Mutex<mpsc::Receiver<AccountPush>>>,
    envelope_push_overflow: Arc<AtomicBool>,
    #[cfg(feature = "p2p")]
    call_push_events: crate::p2p::CallPushEvents,
    #[cfg(feature = "p2p")]
    call_connection_changes: watch::Sender<()>,
    reader_started: Arc<AtomicBool>,
    reader_stop: CancellationToken,
    resume: Arc<ParkingMutex<Option<WireResumeState>>>,
}

enum BearerClose {
    Retire,
    #[cfg(feature = "updates")]
    SuspendApplication,
    ReconnectApplication,
}

/// Relays transport changes to the owning application without retaining its session.
struct TransportReadiness(watch::Sender<()>);

impl ConnectionStateHandler for TransportReadiness {
    /// Keeps duplicate Wire2 state callbacks out of the application readiness stream.
    fn on_state_change(&self, old: WireState, new: WireState) {
        if old != new {
            self.0.send_replace(());
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) type ReaderTask = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
#[cfg(target_arch = "wasm32")]
pub(crate) type ReaderTask = Pin<Box<dyn Future<Output = ()> + 'static>>;

/// Dispatches a persisted application queue alongside the Wire2 reader.
#[async_trait(?Send)]
pub(crate) trait AccountSendQueue: Send + Sync {
    /// Runs until the transport or application binding ends.
    async fn drive(&self);
}

/// Runs account catch-up alongside the wire reader when the server signals durable changes.
#[async_trait(?Send)]
pub trait AccountWakeupHandler: Send + Sync {
    /// Requests synchronization from the locally committed position.
    async fn catch_up(&self);

    /// Fetches a pending dialog page independently of account PUSH and difference recovery.
    async fn continue_dialog_snapshot(&self) {}

    /// Confirms a pending device inbox batch when its interval elapses.
    async fn continue_inbox_confirmation(&self) {}

    /// Fills a persistent device inbox gap after its hold interval.
    async fn fill_inbox_gap(&self) {}

    /// Observes a packet in wire order before the account worker can apply it.
    fn observe_envelope_push(
        &self,
        _scope: &EnvelopeSyncScope,
        _session: &SessionHandle,
        _updates: &UkUpdates,
    ) {
    }

    /// Applies a typed direct push or repairs the cursor from the server difference.
    async fn apply_envelope_push(&self, _scope: &EnvelopeSyncScope, _updates: &UkUpdates) {
        self.catch_up().await;
    }
}

enum InboxTask {
    Confirm,
    FillGap,
}

/// Moves typed account packets out of the wire reader without waiting on storage.
struct AccountPushRouter {
    client: Weak<
        MessageClient<TransportManagerConnection, InMemoryClientStorage, InMemoryStateManager>,
    >,
    handler: watch::Sender<Option<Weak<dyn AccountWakeupHandler>>>,
    pending: mpsc::Sender<AccountPush>,
    overflow: Arc<AtomicBool>,
    #[cfg(feature = "p2p")]
    call_push_events: crate::p2p::CallPushEvents,
}

/// A decoded packet bound to the account and device authenticated when it arrived.
struct AccountPush {
    scope: EnvelopeSyncScope,
    updates: UkUpdates,
}

impl EnvelopePushHandler for AccountPushRouter {
    /// Claims typed account pushes while the authenticated SDK store is attached.
    fn on_envelope_push(
        &self,
        updates: &UkUpdates,
        app_id: i64,
        account_ref: String,
        device_ref: String,
    ) -> bool {
        let scope = EnvelopeSyncScope {
            app_id,
            account_ref,
            device_ref,
        };
        let active_session = || {
            self.client
                .upgrade()
                .and_then(|client| client.session_handle())
        };
        #[cfg(feature = "p2p")]
        if let Some(session) = active_session() {
            self.call_push_events.observe(&scope, &session, updates);
        }
        let Some(handler) = self.handler.borrow().as_ref().and_then(Weak::upgrade) else {
            return false;
        };
        let typing = realtime_typing_push(updates, app_id).is_some();
        if !typing
            && !extract_update_list(updates).iter().any(|update| {
                update.is_canonical_read_receipt()
                    || matches!(
                        &update.kind,
                        Some(
                            uk_update::Kind::UpdateMessage(_)
                                | uk_update::Kind::UpdateState(_)
                                | uk_update::Kind::UpdateQts(_)
                        )
                    )
            })
        {
            return false;
        }
        // Preserve queue capacity for position-bearing pushes. Typing cannot be replayed.
        if typing && self.pending.capacity() <= self.pending.max_capacity() / 2 {
            return true;
        }
        if !typing {
            if let Some(session) = active_session() {
                handler.observe_envelope_push(&scope, &session, updates);
            }
        }
        let push = AccountPush {
            scope,
            updates: updates.clone(),
        };
        if let Err(error) = self.pending.try_send(push) {
            if !typing {
                self.overflow.store(true, Ordering::Release);
                tracing::debug!(reason = %error, "account PUSH queued for difference recovery");
            }
        }
        true
    }
}

impl ProtocolClientRuntime {
    pub async fn connect(transport_config: TransportConfig) -> Result<Self> {
        Self::connect_with_client_config(transport_config, ClientConfig::default()).await
    }

    /// Opens the transport required by the protocol profile before the handshake.
    pub async fn connect_with_client_config(
        transport_config: TransportConfig,
        client_config: ClientConfig,
    ) -> Result<Self> {
        Self::connect_with_readiness(transport_config, client_config, None).await
    }

    /// Connects a runtime and installs a readiness signal only for its application owner.
    pub(crate) async fn connect_with_readiness(
        mut transport_config: TransportConfig,
        client_config: ClientConfig,
        readiness: Option<watch::Sender<()>>,
    ) -> Result<Self> {
        if client_config
            .wire
            .as_ref()
            .is_some_and(|wire| wire.transport == TransportKind::Wss)
        {
            if transport_config.preferred_transport == Some(TransportType::Tcp) {
                return Err(SdkError::Config(
                    "Wire2 WSS profile requires WebSocket transport".into(),
                ));
            }
            transport_config.preferred_transport = Some(TransportType::WebSocket);
            transport_config.enable_fallback = false;
            tracing::debug!("Selected WebSocket transport for the Wire2 WSS profile");
        }

        let remote_addr = transport_config.server_url.clone();
        let mut manager = TransportManager::new(transport_config).await?;
        manager.connect().await?;

        let connection_id = format!("transport-{}", uuid::Uuid::new_v4());
        let manager = Arc::new(Mutex::new(manager));
        let connection =
            TransportManagerConnection::new(manager.clone(), connection_id, Some(remote_addr));

        let storage = Arc::new(InMemoryClientStorage::new());
        let state_manager = Arc::new(InMemoryStateManager::new());
        let mut client = MessageClient::new(connection, storage, state_manager, client_config);
        #[cfg(feature = "p2p")]
        let call_connection_changes = readiness.unwrap_or_else(|| watch::channel(()).0);
        #[cfg(feature = "p2p")]
        let readiness = Some(call_connection_changes.clone());
        if let Some(signal) = readiness {
            client.register_connection_state_handler(Box::new(TransportReadiness(signal)));
        }
        let client = Arc::new(client);
        let received_updates = Arc::new(ParkingMutex::new(VecDeque::new()));
        let account_wakeup_handler = watch::Sender::new(None);
        let envelope_push_overflow = Arc::new(AtomicBool::new(false));
        let (push_sender, push_receiver) = mpsc::channel(256);
        #[cfg(feature = "p2p")]
        let call_push_events = crate::p2p::CallPushEvents::new();
        client.register_envelope_push_handler(Box::new(AccountPushRouter {
            client: Arc::downgrade(&client),
            handler: account_wakeup_handler.clone(),
            pending: push_sender,
            overflow: envelope_push_overflow.clone(),
            #[cfg(feature = "p2p")]
            call_push_events: call_push_events.clone(),
        }));

        let update_state = {
            let mut processor = client.update_processor().write();
            processor.register_handler(Box::new(ReceivedUpdatesHandler::new(
                received_updates.clone(),
            )));
            attach_state_sync_handler(&mut processor)
        };

        Ok(Self {
            client,
            update_state,
            received_updates,
            transport_manager: manager,
            account_wakeup_handler,
            account_catch_up: Arc::new(Notify::new()),
            account_send_queue: watch::Sender::new(None),
            dialog_snapshot_wakeup: Arc::new(Notify::new()),
            inbox_confirmation_wakeup: Arc::new(Notify::new()),
            inbox_gap_wakeup: Arc::new(Notify::new()),
            envelope_pushes: Arc::new(Mutex::new(push_receiver)),
            envelope_push_overflow,
            #[cfg(feature = "p2p")]
            call_push_events,
            #[cfg(feature = "p2p")]
            call_connection_changes,
            reader_started: Arc::new(AtomicBool::new(false)),
            reader_stop: CancellationToken::new(),
            resume: Arc::new(ParkingMutex::new(None)),
        })
    }

    pub fn update_state(&self) -> Arc<ParkingMutex<UpdateStateMachine>> {
        self.update_state.clone()
    }

    pub fn client(
        &self,
    ) -> Arc<MessageClient<TransportManagerConnection, InMemoryClientStorage, InMemoryStateManager>>
    {
        self.client.clone()
    }

    pub fn set_app_id(&self, app_id: i64) -> Result<()> {
        self.client
            .set_app_id(app_id)
            .map_err(|err| crate::errors::SdkError::InternalError(err.to_string()))
    }

    pub fn app_id(&self) -> Result<i64> {
        self.client
            .app_id()
            .map_err(|err| crate::errors::SdkError::InternalError(err.to_string()))
    }

    pub fn set_invoke_mode(&self, mode: ApiInvokeModeValue) -> Result<()> {
        self.client
            .set_invoke_mode(mode)
            .map_err(|err| crate::errors::SdkError::InternalError(err.to_string()))
    }

    pub fn invoke_mode(&self) -> Result<ApiInvokeModeValue> {
        self.client
            .invoke_mode()
            .map_err(|err| crate::errors::SdkError::InternalError(err.to_string()))
    }

    pub fn set_invoke_layer(&self, layer: i32) -> Result<()> {
        self.client
            .set_invoke_layer(layer)
            .map_err(|err| crate::errors::SdkError::InternalError(err.to_string()))
    }

    pub fn invoke_layer(&self) -> Result<i32> {
        self.client
            .invoke_layer()
            .map_err(|err| crate::errors::SdkError::InternalError(err.to_string()))
    }

    pub fn drain_received_updates(&self) -> Vec<UkUpdates> {
        let mut queue = self.received_updates.lock();
        queue.drain(..).collect()
    }

    /// Subscribes to online call events for this authenticated device.
    #[cfg(feature = "p2p")]
    pub fn subscribe_wire2_p2p_calls(&self) -> Result<crate::p2p::Wire2P2pCallEvents> {
        let rpc = Arc::new(super::session_rpc::ProtocolClientRpcTransport::from_runtime(self));
        self.call_push_events.subscribe(
            rpc,
            self.reader_stop.clone(),
            self.call_connection_changes.subscribe(),
        )
    }

    /// Bind the identity of an external (gateway token) authentication to this runtime's wire2 channel;
    /// performs the Noise XK handshake first when needed. No key material is passed or stored.
    pub async fn restore_pre_authenticated_session(
        &self,
        device_id: i64,
        session_id: i64,
    ) -> Result<()> {
        self.client
            .restore_pre_authenticated_session(device_id, session_id)
            .await
            .map_err(|err| crate::errors::SdkError::InternalError(err.to_string()))
    }

    /// Stops the runtime reader, retires authenticated state and closes the bearer.
    pub async fn disconnect(&self) -> Result<()> {
        self.close_bearer(BearerClose::Retire).await
    }

    /// Stops the bearer while the owning application still authorizes local history.
    #[cfg(feature = "updates")]
    pub(crate) async fn suspend_application_bearer(&self) -> Result<()> {
        self.close_bearer(BearerClose::SuspendApplication).await
    }

    /// Retires lost connections before waking the application to take their resume proof.
    async fn close_bearer(&self, reason: BearerClose) -> Result<()> {
        {
            let mut resume = self.resume.lock();
            *resume = match reason {
                BearerClose::Retire => {
                    self.client.retire_transport();
                    None
                }
                #[cfg(feature = "updates")]
                BearerClose::SuspendApplication => self.client.retire_application_transport(false),
                BearerClose::ReconnectApplication => self.client.retire_application_transport(true),
            };
            self.reader_stop.cancel();
        }
        let mut manager = self.transport_manager.lock().await;
        manager.disconnect().await
    }

    /// Consumes the old proof only when the replacement bearer is ready for its handshake.
    pub(crate) fn take_wire_resume(&self) -> Option<WireResumeState> {
        self.resume.lock().take()
    }

    /// Reports explicit teardown to the owning application lifecycle.
    #[cfg(feature = "updates")]
    pub(crate) fn reader_shutdown(&self) -> CancellationToken {
        self.reader_stop.clone()
    }

    pub fn start_receive_loop(&self) {
        self.start_reader(None, None);
    }

    /// Starts one reader and an attached task which ends with this connection.
    pub(crate) fn start_receive_loop_with(
        &self,
        task: ReaderTask,
        lifetime: Option<ReaderTask>,
    ) -> Result<()> {
        if !self.start_reader(Some(task), lifetime) {
            return Err(SdkError::Config(
                "IM reader has already started or disconnected".into(),
            ));
        }
        Ok(())
    }

    /// Claims the single reader before handing network events to the receive executor.
    fn start_reader(&self, task: Option<ReaderTask>, lifetime: Option<ReaderTask>) -> bool {
        if self.reader_stop.is_cancelled() || self.reader_started.swap(true, Ordering::AcqRel) {
            return false;
        }
        spawn_receive_loop(self.clone(), task, lifetime);
        true
    }

    /// Gives the RPC transport access to the catch-up registration used by the reader.
    pub(crate) fn account_wakeup_registration(
        &self,
    ) -> watch::Sender<Option<Weak<dyn AccountWakeupHandler>>> {
        self.account_wakeup_handler.clone()
    }

    /// Starts the first difference for a freshly attached application account.
    #[cfg(any(feature = "updates", not(target_arch = "wasm32")))]
    pub(crate) fn schedule_account_catch_up(&self) {
        self.account_catch_up.notify_one();
    }

    /// Installs the account dispatcher without retaining the application session.
    pub(crate) fn attach_account_send_queue(&self, handler: Weak<dyn AccountSendQueue>) {
        self.account_send_queue.send_replace(Some(handler));
    }

    /// Provides the coalescing signal for one pending dialog continuation per runtime.
    pub(crate) fn dialog_snapshot_wakeup(&self) -> Arc<Notify> {
        Arc::clone(&self.dialog_snapshot_wakeup)
    }

    /// Provides the coalescing signal for pending device inbox confirmation.
    pub(crate) fn inbox_confirmation_wakeup(&self) -> Arc<Notify> {
        Arc::clone(&self.inbox_confirmation_wakeup)
    }

    /// Provides the device gap signal without delaying account push delivery.
    pub(crate) fn inbox_gap_wakeup(&self) -> Arc<Notify> {
        Arc::clone(&self.inbox_gap_wakeup)
    }

    /// Polls the wire reader and SDK catch-up together on the runtime's local executor.
    async fn receive_with_account_sync(
        &self,
        task: Option<ReaderTask>,
        lifetime: Option<ReaderTask>,
    ) {
        let guarded = lifetime.is_some();
        let lifetime = async {
            match lifetime {
                Some(closed) => closed.await,
                None => std::future::pending::<()>().await,
            }
        };
        let companion = async {
            if let Some(task) = task {
                task.await;
            }
            if !guarded {
                // External hosts retain responsibility for their own connection.
                std::future::pending::<()>().await;
            }
        };
        let active = async {
            tokio::select! {
                result = self.client.receive_loop() => {
                    let Err(error) = result else { return false; };
                    tracing::warn!(%error, "receive_loop stopped");
                    true
                }
                () = self.drive_account_sync() => false,
                () = self.drive_account_send_queue() => false,
                () = self.drive_dialog_snapshots() => false,
                () = self.drive_inbox_task(&self.inbox_confirmation_wakeup, InboxTask::Confirm) => false,
                () = self.drive_inbox_task(&self.inbox_gap_wakeup, InboxTask::FillGap) => false,
                () = companion => false,
            }
        };
        let close = tokio::select! {
            biased;
            () = self.reader_stop.cancelled() => None,
            () = lifetime => Some(false),
            recover = active => guarded.then_some(recover),
        };
        if let Some(recover) = close {
            let reason = if recover {
                BearerClose::ReconnectApplication
            } else {
                BearerClose::Retire
            };
            if self.close_bearer(reason).await.is_err() {
                tracing::debug!("application IM transport already closing");
            }
        }
        self.reader_started.store(false, Ordering::Release);
    }

    /// Polls outbound RPCs while the independent wire reader processes replies.
    async fn drive_account_send_queue(&self) {
        let mut registration = self.account_send_queue.subscribe();
        let handler = registration
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|registered| registered.as_ref().and_then(Weak::upgrade));
        if let Some(handler) = handler {
            handler.drive().await;
        }
        std::future::pending::<()>().await;
    }

    /// Lets snapshot RPCs run while the wire reader and account stream remain responsive.
    async fn drive_dialog_snapshots(&self) {
        let mut registration = self.account_wakeup_handler.subscribe();
        loop {
            self.dialog_snapshot_wakeup.notified().await;
            let handler = registration
                .borrow_and_update()
                .as_ref()
                .and_then(Weak::upgrade);
            if let Some(handler) = handler {
                tokio::select! {
                    biased;
                    _ = registration.changed() => {}
                    () = handler.continue_dialog_snapshot() => {}
                }
            }
        }
    }

    /// Drives one inbox task while the wire reader and account queue continue to handle frames.
    async fn drive_inbox_task(&self, wakeup: &Notify, task: InboxTask) {
        let mut registration = self.account_wakeup_handler.subscribe();
        loop {
            wakeup.notified().await;
            let handler = registration
                .borrow_and_update()
                .as_ref()
                .and_then(Weak::upgrade);
            if let Some(handler) = handler {
                tokio::select! {
                    biased;
                    _ = registration.changed() => {}
                    () = async {
                        match task {
                            InboxTask::Confirm => handler.continue_inbox_confirmation().await,
                            InboxTask::FillGap => handler.fill_inbox_gap().await,
                        }
                    } => {}
                }
            }
        }
    }

    /// Delivers account PUSH and WAKEUP alongside the wire reader and RPC response callbacks.
    async fn drive_account_sync(&self) {
        let mut registration = self.account_wakeup_handler.subscribe();
        let mut pending = self.envelope_pushes.lock().await;
        loop {
            let push = tokio::select! {
                () = self.account_catch_up.notified() => None,
                () = self.client.wait_for_sync_wakeup() => None,
                push = pending.recv() => push,
            };
            let handler = {
                let Ok(attached) = registration
                    .wait_for(|handler| {
                        handler
                            .as_ref()
                            .is_some_and(|handler| handler.strong_count() > 0)
                    })
                    .await
                else {
                    return;
                };
                attached.as_ref().and_then(Weak::upgrade)
            };
            if let Some(handler) = handler {
                let negotiated = self.client.session_handle().is_some_and(|session| {
                    session.has_capability(MESSAGE_ENVELOPE_V2)
                        && session.session.lock().is_authenticated()
                });
                if negotiated {
                    if let Some(push) = push.as_ref() {
                        handler
                            .apply_envelope_push(&push.scope, &push.updates)
                            .await;
                    }
                    if push.is_none() || self.envelope_push_overflow.swap(false, Ordering::AcqRel) {
                        handler.catch_up().await;
                    }
                }
            }
        }
    }

    pub async fn report_init_connection(&self, request: InitConnectionRequest) -> Result<bool> {
        if request.api_id <= 0 {
            return Err(crate::errors::SdkError::invalid_input(
                "initConnection api_id must be positive",
            ));
        }
        if request.query.is_empty() {
            return Err(crate::errors::SdkError::invalid_input(
                "initConnection query cannot be empty",
            ));
        }
        self.client
            .send_request(
                im_protocol::protocol::ApiMethodId::ApiInitconnection as i32,
                request.encode_to_vec(),
                None,
            )
            .await
            .map(|_| true)
            .map_err(|err| crate::errors::SdkError::Network(err.to_string()))
    }

    pub async fn connection_state(&self) -> TransportState {
        let manager = self.transport_manager.lock().await;
        manager.get_state().await
    }

    /// Returns the endpoint selected for this runtime.
    pub async fn server_url(&self) -> String {
        self.transport_manager.lock().await.server_url().to_owned()
    }
}

/// Diagnostic emitted when a file-transfer-only runtime receives unexpected data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRuntimeDiagnostic {
    pub connection_id: String,
    pub reason: String,
}

/// File-transfer-only runtime.
///
/// This runtime owns a dedicated connection, does not register UpdateProcessor
/// handlers, and never starts the normal message receive loop.
#[derive(Clone)]
pub struct FileProtocolRuntime {
    client:
        Arc<MessageClient<TransportManagerConnection, InMemoryClientStorage, InMemoryStateManager>>,
    transport_manager: Arc<Mutex<TransportManager>>,
    connection_id: String,
    config: FileTransferConnectionConfig,
    diagnostics: Arc<ParkingMutex<Vec<FileRuntimeDiagnostic>>>,
}

impl FileProtocolRuntime {
    pub async fn connect(
        transport_config: TransportConfig,
        client_config: ClientConfig,
        config: FileTransferConnectionConfig,
    ) -> Result<Self> {
        let remote_addr = transport_config.server_url.clone();
        let mut manager = TransportManager::new(transport_config).await?;
        manager.connect().await?;

        let connection_id = format!("file-transfer-{}", uuid::Uuid::new_v4());
        let manager = Arc::new(Mutex::new(manager));
        let connection = TransportManagerConnection::new(
            manager.clone(),
            connection_id.clone(),
            Some(remote_addr),
        );
        let storage = Arc::new(InMemoryClientStorage::new());
        let state_manager = Arc::new(InMemoryStateManager::new());
        let client = Arc::new(MessageClient::new(
            connection,
            storage,
            state_manager,
            client_config,
        ));
        client
            .set_invoke_mode(ApiInvokeModeValue::ApiInvokeModeWithoutUpdates)
            .map_err(|err| SdkError::InternalError(err.to_string()))?;
        client
            .set_invoke_layer(0)
            .map_err(|err| SdkError::InternalError(err.to_string()))?;

        Ok(Self {
            client,
            transport_manager: manager,
            connection_id,
            config,
            diagnostics: Arc::new(ParkingMutex::new(Vec::new())),
        })
    }

    pub fn rpc_transport(&self) -> FileProtocolRpcTransport {
        FileProtocolRpcTransport {
            runtime: Arc::new(self.clone()),
        }
    }

    pub fn connection_id(&self) -> &str {
        &self.connection_id
    }

    pub fn drain_diagnostics(&self) -> Vec<FileRuntimeDiagnostic> {
        let mut diagnostics = self.diagnostics.lock();
        diagnostics.drain(..).collect()
    }

    pub fn set_app_id(&self, app_id: i64) -> Result<()> {
        self.client
            .set_app_id(app_id)
            .map_err(|err| SdkError::InternalError(err.to_string()))
    }

    /// Bind the identity of an external (gateway token) authentication to this runtime's wire2 channel;
    /// performs the Noise XK handshake first when needed. No key material is passed or stored.
    pub async fn restore_pre_authenticated_session(
        &self,
        device_id: i64,
        session_id: i64,
    ) -> Result<()> {
        self.client
            .restore_pre_authenticated_session(device_id, session_id)
            .await
            .map_err(|err| SdkError::InternalError(err.to_string()))
    }

    pub async fn disconnect(&self) -> Result<()> {
        let mut manager = self.transport_manager.lock().await;
        manager.disconnect().await
    }

    async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
        if !is_file_transfer_rpc_method_id(request.method_id) {
            return Err(SdkError::Config(format!(
                "file runtime rejects non-file RPC method_id={}",
                request.method_id
            )));
        }
        if request.invoke_mode != ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32 {
            return Err(SdkError::Config(format!(
                "file runtime requires WITHOUT_UPDATES for method_id={}",
                request.method_id
            )));
        }
        if request.invoke_layer != 0 {
            return Err(SdkError::Config(format!(
                "file runtime requires invoke_layer=0 for method_id={}",
                request.method_id
            )));
        }

        let request_id = request.request_id;
        let request_method_id = request.method_id;
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let mut receiver = Box::pin(receiver);
        let callback: Box<dyn im_protocol::client::ResponseCallback> =
            Box::new(FileResponseCallback::new(sender));
        self.client
            .send_api_request(request, Some(callback))
            .await
            .map_err(|err| SdkError::InternalError(format!("file rpc send failed: {}", err)))?;

        let timeout = StdDuration::from_millis(self.config.request_timeout_ms.max(1));
        let deadline = Instant::now() + timeout;
        loop {
            match crate::time::timeout(StdDuration::from_millis(1), &mut receiver).await {
                Ok(outcome) => {
                    return match outcome.map_err(|_| {
                        SdkError::InternalError(format!(
                            "file rpc callback dropped: method_id={}, request_id={}",
                            request_method_id, request_id
                        ))
                    })? {
                        FileRpcCallbackOutcome::Success(data) => Ok(data),
                        FileRpcCallbackOutcome::Error { code, message } => {
                            Err(crate::SdkError::api_failure(code, message))
                        }
                        FileRpcCallbackOutcome::Timeout => Err(SdkError::Network(format!(
                            "file rpc timeout: method_id={}, request_id={}",
                            request_method_id, request_id
                        ))),
                    };
                }
                Err(_) if Instant::now() >= deadline => {
                    let _ = self.client.rpc_client().cancel_request(request_id);
                    return Err(SdkError::Network(format!(
                        "file rpc timeout: method_id={}, request_id={}",
                        request_method_id, request_id
                    )));
                }
                Err(_) => {}
            }

            let frame = {
                let mut manager = self.transport_manager.lock().await;
                manager.try_receive().await
            }?;

            let Some(bytes) = frame else {
                crate::time::sleep(StdDuration::from_millis(5)).await;
                continue;
            };

            if let Some(reason) = self.handle_file_runtime_frame(&bytes).await? {
                self.record_diagnostic_and_disconnect(reason.clone()).await;
                return Err(SdkError::Network(reason));
            }

            if let Ok(outcome) =
                crate::time::timeout(StdDuration::from_millis(0), &mut receiver).await
            {
                return match outcome.map_err(|_| {
                    SdkError::InternalError(format!(
                        "file rpc callback dropped: method_id={}, request_id={}",
                        request_method_id, request_id
                    ))
                })? {
                    FileRpcCallbackOutcome::Success(data) => Ok(data),
                    FileRpcCallbackOutcome::Error { code, message } => {
                        Err(crate::SdkError::api_failure(code, message))
                    }
                    FileRpcCallbackOutcome::Timeout => Err(SdkError::Network(format!(
                        "file rpc timeout: method_id={}, request_id={}",
                        request_method_id, request_id
                    ))),
                };
            }
        }
    }

    async fn handle_file_runtime_frame(&self, bytes: &[u8]) -> Result<Option<String>> {
        // every frame must open with this runtime's wire2 session (AEAD); plaintext or legacy frames fail here
        let messages = self.client.open_inbound_frame(bytes).await.map_err(|err| {
            SdkError::Network(format!("file runtime wire2 frame rejected: {err}"))
        })?;
        if let Err(reason) = file_runtime_disposition(&messages) {
            return Ok(Some(reason));
        }
        self.client
            .handle_inbound_messages(messages)
            .await
            .map_err(|err| SdkError::InternalError(err.to_string()))?;
        Ok(None)
    }

    async fn record_diagnostic_and_disconnect(&self, reason: String) {
        tracing::error!(
            target: "sdk.file_protocol_runtime",
            connection_id = %self.connection_id,
            reason = %reason,
            "file-transfer-only runtime received unexpected frame"
        );
        self.diagnostics.lock().push(FileRuntimeDiagnostic {
            connection_id: self.connection_id.clone(),
            reason,
        });
        let _ = self.disconnect().await;
    }
}

#[derive(Clone)]
pub struct FileProtocolRpcTransport {
    runtime: Arc<FileProtocolRuntime>,
}

#[async_trait(?Send)]
impl SessionRpcTransport for FileProtocolRpcTransport {
    async fn call(&self, method_id: i32, payload: Vec<u8>) -> Result<i64> {
        let _ = payload;
        Err(SdkError::Config(format!(
            "file runtime does not support fire-and-forget RPC method_id={method_id}"
        )))
    }

    async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
        self.runtime.call_api_request_with_response(request).await
    }
}

enum FileRpcCallbackOutcome {
    Success(Vec<u8>),
    Error { code: i32, message: String },
    Timeout,
}

struct FileResponseCallback {
    sender: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<FileRpcCallbackOutcome>>>,
}

impl FileResponseCallback {
    fn new(sender: tokio::sync::oneshot::Sender<FileRpcCallbackOutcome>) -> Self {
        Self {
            sender: std::sync::Mutex::new(Some(sender)),
        }
    }

    fn complete(&self, outcome: FileRpcCallbackOutcome) {
        if let Ok(mut guard) = self.sender.lock() {
            if let Some(sender) = guard.take() {
                let _ = sender.send(outcome);
            }
        }
    }
}

impl im_protocol::client::ResponseCallback for FileResponseCallback {
    fn on_success(&self, response: &ApiResponse) {
        match response.result.as_ref() {
            Some(api_response::Result::Data(data)) => {
                self.complete(FileRpcCallbackOutcome::Success(data.clone()))
            }
            Some(api_response::Result::Error(error)) => self.on_error(error),
            None => self.complete(FileRpcCallbackOutcome::Error {
                code: 500,
                message: "missing file rpc response payload".to_string(),
            }),
        }
    }

    fn on_error(&self, error: &ApiError) {
        let message = if error.details.trim().is_empty() {
            error.message.clone()
        } else {
            format!("{}: {}", error.message, error.details)
        };
        self.complete(FileRpcCallbackOutcome::Error {
            code: error.code,
            message,
        });
    }

    fn on_timeout(&self) {
        self.complete(FileRpcCallbackOutcome::Timeout);
    }
}

/// File-transfer-only connections accept RPC results and connection housekeeping only; a PUSH (or any other
/// application message) is a protocol misuse that closes the runtime.
fn file_runtime_disposition(messages: &[WireMessage]) -> std::result::Result<(), String> {
    for message in messages {
        match message.fields {
            Fields::Response { .. }
            | Fields::Error { .. }
            | Fields::Pong { .. }
            | Fields::Session { .. } => {}
            Fields::Push { .. } => return Err("file runtime received UkUpdates PUSH".to_string()),
            other => {
                return Err(format!(
                    "file runtime received unexpected {} message",
                    other.kind().name()
                ))
            }
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
/// Starts a local executor owned by the active receive loop.
fn spawn_receive_loop(
    client_runtime: ProtocolClientRuntime,
    task: Option<ReaderTask>,
    lifetime: Option<ReaderTask>,
) {
    let pool = tokio_util::task::LocalPoolHandle::new(1);
    let reader_pool = pool.clone();
    pool.spawn_pinned(move || async move {
        let _reader_pool = reader_pool;
        client_runtime
            .receive_with_account_sync(task, lifetime)
            .await;
    });
}

#[cfg(target_arch = "wasm32")]
/// Starts the receive loop on the browser executor.
fn spawn_receive_loop(
    client_runtime: ProtocolClientRuntime,
    task: Option<ReaderTask>,
    lifetime: Option<ReaderTask>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        client_runtime
            .receive_with_account_sync(task, lifetime)
            .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform_adapter::TransportType;
    use im_protocol::protocol::{api_response, ApiResponse};
    use im_protocol::protocol::{uk_updates, UpdateShortMessageCtor};
    use std::sync::Mutex as StdMutex;

    fn short_update_with_id(id: i32) -> UkUpdates {
        UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShortMessage(
                UpdateShortMessageCtor {
                    out: None,
                    mentioned: None,
                    media_unread: None,
                    silent: None,
                    id,
                    user_id: 1001,
                    message: "buffered".to_string(),
                    pts: id,
                    pts_count: 1,
                    date: 1_700_000_000 + id,
                    fwd_from: None,
                    via_bot_id: None,
                    reply_to: None,
                    entities: Vec::new(),
                    ttl_period: None,
                },
            )),
        }
    }

    struct FlagCallback {
        data: Arc<StdMutex<Option<Vec<u8>>>>,
    }

    impl im_protocol::client::ResponseCallback for FlagCallback {
        fn on_success(&self, response: &ApiResponse) {
            if let Some(api_response::Result::Data(data)) = response.result.as_ref() {
                *self.data.lock().expect("callback lock") = Some(data.clone());
            }
        }

        fn on_error(&self, _error: &ApiError) {}

        fn on_timeout(&self) {}
    }

    async fn test_file_runtime() -> FileProtocolRuntime {
        let transport_config = TransportConfig {
            server_url: "ws://127.0.0.1:9/ws".to_string(),
            preferred_transport: Some(TransportType::WebSocket),
            ..Default::default()
        };
        let remote_addr = transport_config.server_url.clone();
        let manager = TransportManager::new(transport_config)
            .await
            .expect("transport manager");
        let manager = Arc::new(Mutex::new(manager));
        let connection_id = "file-runtime-test".to_string();
        let connection = TransportManagerConnection::new(
            manager.clone(),
            connection_id.clone(),
            Some(remote_addr),
        );
        let storage = Arc::new(InMemoryClientStorage::new());
        let state_manager = Arc::new(InMemoryStateManager::new());
        let client = Arc::new(MessageClient::new(
            connection,
            storage,
            state_manager,
            ClientConfig::default(),
        ));

        FileProtocolRuntime {
            client,
            transport_manager: manager,
            connection_id,
            config: FileTransferConnectionConfig::default(),
            diagnostics: Arc::new(ParkingMutex::new(Vec::new())),
        }
    }

    #[tokio::test]
    async fn file_runtime_rejects_plaintext_or_legacy_response_frames() {
        // the retired path accepted plaintext ApiResponse / AES-IGE frames; wire2 requires an AEAD record
        let runtime = test_file_runtime().await;
        let callback_data = Arc::new(StdMutex::new(None));
        runtime
            .client
            .rpc_client()
            .register_pending_request(
                7001,
                StdDuration::from_secs(30),
                Some(Box::new(FlagCallback {
                    data: callback_data.clone(),
                })),
                0,
            )
            .expect("register request");
        let plaintext = ApiResponse {
            request_id: 7001,
            success: true,
            result: Some(api_response::Result::Data(vec![1, 2, 3])),
            ..Default::default()
        }
        .encode_to_vec();
        let mcav = vec![
            0x4d, 0x43, 0x41, 0x56, 0, 1, 0, 0, 0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0, 1, 0, 0, 0, 0,
        ];
        for frame in [plaintext, mcav] {
            assert!(runtime.handle_file_runtime_frame(&frame).await.is_err());
        }
        assert_eq!(
            *callback_data.lock().expect("callback lock"),
            None,
            "no unauthenticated response completes a call"
        );
        assert_eq!(
            runtime
                .client
                .rpc_client()
                .pending_count()
                .expect("pending"),
            1
        );
    }

    #[tokio::test]
    async fn file_runtime_rejects_gateway_control_text() {
        // wire2-spec §2 (P2-WIRE): JSON text is never protocol input; replaces `file_runtime_ignores_gateway_control_text`
        let runtime = test_file_runtime().await;
        let err = runtime
            .handle_file_runtime_frame(br#"{"type":"auth_success"}"#)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("WIRE_UNEXPECTED_FRAME"), "{err}");
    }

    #[test]
    fn file_runtime_disposition_rejects_pushes_and_accepts_rpc_results() {
        let response = WireMessage::new(
            Fields::Response {
                request_id: 1,
                method_id: 562,
            },
            vec![],
        );
        let error = WireMessage::new(
            Fields::Error {
                request_id: 2,
                method_id: 562,
            },
            vec![],
        );
        let pong = WireMessage::new(
            Fields::Pong {
                ping_id: 1,
                sent_at_us: 0,
            },
            vec![],
        );
        assert_eq!(file_runtime_disposition(&[response, error, pong]), Ok(()));
        let push = WireMessage::new(
            Fields::Push {
                push_seq: 1,
                update_id: 0x74ae_4240,
            },
            vec![],
        );
        assert_eq!(
            file_runtime_disposition(&[push]),
            Err("file runtime received UkUpdates PUSH".to_string())
        );
        let wakeup = WireMessage::new(Fields::Wakeup { reason: 1 }, vec![]);
        assert!(file_runtime_disposition(&[wakeup])
            .unwrap_err()
            .contains("WAKEUP"));
    }

    #[test]
    fn test_received_updates_handler_preserves_order() {
        let queue = Arc::new(ParkingMutex::new(VecDeque::new()));
        let handler = ReceivedUpdatesHandler::new(queue.clone());

        handler.handle(&short_update_with_id(1)).unwrap();
        handler.handle(&short_update_with_id(2)).unwrap();

        let queue = queue.lock();
        assert_eq!(queue.len(), 2);

        let first = queue
            .front()
            .and_then(|updates| match updates.kind.as_ref() {
                Some(uk_updates::Kind::UpdateShortMessage(value)) => Some(value.id),
                _ => None,
            })
            .unwrap();
        let second = queue
            .back()
            .and_then(|updates| match updates.kind.as_ref() {
                Some(uk_updates::Kind::UpdateShortMessage(value)) => Some(value.id),
                _ => None,
            })
            .unwrap();

        assert_eq!(first, 1);
        assert_eq!(second, 2);
    }

    #[test]
    fn test_received_updates_handler_keeps_bounded_buffer() {
        let queue = Arc::new(ParkingMutex::new(VecDeque::new()));
        let handler = ReceivedUpdatesHandler::new(queue.clone());

        for id in 0..5000 {
            handler.handle(&short_update_with_id(id)).unwrap();
        }

        let queue = queue.lock();
        assert_eq!(queue.len(), 4096);

        let oldest = queue
            .front()
            .and_then(|updates| match updates.kind.as_ref() {
                Some(uk_updates::Kind::UpdateShortMessage(value)) => Some(value.id),
                _ => None,
            })
            .unwrap();
        let newest = queue
            .back()
            .and_then(|updates| match updates.kind.as_ref() {
                Some(uk_updates::Kind::UpdateShortMessage(value)) => Some(value.id),
                _ => None,
            })
            .unwrap();

        assert_eq!(oldest, 5000 - 4096);
        assert_eq!(newest, 4999);
    }
}
