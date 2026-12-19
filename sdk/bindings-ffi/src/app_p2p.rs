//! UniFFI adapters for platform-scoped P2P sessions.

use std::sync::Arc;

use mp_sdk_core::p2p::{
    P2pClient as CoreClient, P2pDiscoveredPeer, P2pMailboxBatch as CoreMailboxBatch,
    P2pPeerEvent as CorePeerEvent, P2pPeerId as CorePeerId,
    P2pPeerSubscription as CoreSubscription,
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

#[cfg(not(feature = "p2p-iroh"))]
use crate::SdkError;
use crate::{error::FfiResult, runtime::InstanceRuntime};

/// Application, account, device and registered endpoint coordinates.
pub struct P2pPeerId {
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
    pub endpoint_id: String,
}

impl From<CorePeerId> for P2pPeerId {
    /// Preserves the gateway's peer coordinates.
    fn from(value: CorePeerId) -> Self {
        Self {
            app_id: value.app_id,
            account_id: value.account_id,
            device_id: value.device_id,
            endpoint_id: value.endpoint_id,
        }
    }
}

/// An online peer and its display metadata.
pub struct P2pPeer {
    pub id: P2pPeerId,
    pub display_name: String,
    pub same_user: bool,
}

impl From<P2pDiscoveredPeer> for P2pPeer {
    /// Converts a peer found by the current application.
    fn from(value: P2pDiscoveredPeer) -> Self {
        Self {
            id: value.id.into(),
            display_name: value.display_name,
            same_user: value.same_user,
        }
    }
}

/// Changes in a device's availability in the online directory.
pub enum P2pPeerState {
    Found,
    Lost,
}

/// A directory event for the subscribed application's peers.
pub struct P2pPeerEvent {
    pub state: P2pPeerState,
    pub peer: P2pPeer,
}

/// The transport that accepted a payload.
pub enum P2pDelivery {
    Sent,
    Queued,
}

/// Receipt for an encrypted payload accepted by the link or mailbox.
pub struct P2pSendReceipt {
    pub trace_id: String,
    pub delivery: P2pDelivery,
}

/// One encrypted payload and its certified sender.
pub struct P2pReceivedMessage {
    pub trace_id: String,
    pub endpoint_id: String,
    pub user_ref: String,
    pub device_key_ref: String,
    pub encrypted_payload: Vec<u8>,
}

/// Applications access P2P through their approved launch ticket.
pub struct P2pClient {
    core: CoreClient,
    runtime: InstanceRuntime,
}

impl P2pClient {
    /// Attaches the same runtime and admission context as the native application.
    pub(crate) fn new(core: CoreClient, runtime: InstanceRuntime) -> Self {
        Self { core, runtime }
    }

    /// Lists authorized online peers, excluding the local device.
    pub async fn discover(&self) -> FfiResult<Vec<P2pPeer>> {
        let core = self.core.clone();
        let peers = self
            .runtime
            .run_local(move || async move { core.discover().await })
            .await??;
        Ok(peers.into_iter().map(P2pPeer::from).collect())
    }

    /// Registers a certified listener on native builds with the Iroh carrier.
    pub async fn listen(&self) -> FfiResult<P2pPeerId> {
        #[cfg(feature = "p2p-iroh")]
        {
            let core = self.core.clone();
            let id = self
                .runtime
                .run_local(move || async move { core.listen().await })
                .await??;
            Ok(id.into())
        }
        #[cfg(not(feature = "p2p-iroh"))]
        Err(SdkError::feature_not_supported())
    }

    /// Resolves and authenticates the registered peer's native link.
    pub async fn connect(&self, peer: P2pPeerId) -> FfiResult<Arc<P2pConnection>> {
        #[cfg(feature = "p2p-iroh")]
        {
            let core = self.core.clone();
            let peer = CorePeerId::new(
                peer.app_id,
                peer.account_id,
                peer.device_id,
                peer.endpoint_id,
            );
            let link = self
                .runtime
                .run_local(move || async move { core.connect(&peer).await })
                .await??;
            Ok(Arc::new(P2pConnection {
                core: Arc::new(link),
                runtime: self.runtime.clone(),
            }))
        }
        #[cfg(not(feature = "p2p-iroh"))]
        {
            let _ = peer;
            Err(SdkError::feature_not_supported())
        }
    }

    /// Drains encrypted messages received on the certified listener.
    pub async fn receive(&self) -> FfiResult<Vec<P2pReceivedMessage>> {
        #[cfg(feature = "p2p-iroh")]
        {
            let core = self.core.clone();
            let received = self
                .runtime
                .run_local(move || async move { core.receive().await })
                .await??;
            Ok(received
                .into_iter()
                .map(|message| P2pReceivedMessage {
                    trace_id: message.trace_id,
                    endpoint_id: message.endpoint_id,
                    user_ref: message.user_ref,
                    device_key_ref: message.device_key_ref,
                    encrypted_payload: message.encrypted_payload,
                })
                .collect())
        }
        #[cfg(not(feature = "p2p-iroh"))]
        Err(SdkError::feature_not_supported())
    }

    /// Creates a cancellable cursor over newly found and lost peers.
    pub fn on_peer(&self) -> FfiResult<Arc<P2pPeerSubscription>> {
        Ok(Arc::new(P2pPeerSubscription {
            core: Arc::new(Mutex::new(self.core.on_peer()?)),
            runtime: self.runtime.clone(),
            cancel: CancellationToken::new(),
        }))
    }

    /// Pulls encrypted mailbox items for this authenticated device.
    pub async fn mailbox_sync(&self, limit: Option<u16>) -> FfiResult<Arc<P2pMailboxBatch>> {
        let core = self.core.clone();
        let batch = self
            .runtime
            .run_local(move || async move { core.mailbox_sync(limit).await })
            .await??;
        Ok(Arc::new(P2pMailboxBatch {
            core: Arc::new(batch),
            runtime: self.runtime.clone(),
        }))
    }
}

/// Independent, cancellable stream of online directory transitions.
pub struct P2pPeerSubscription {
    core: Arc<Mutex<CoreSubscription>>,
    runtime: InstanceRuntime,
    cancel: CancellationToken,
}

impl P2pPeerSubscription {
    /// Waits asynchronously and stops if the caller cancels or the launch ends.
    pub async fn next(&self) -> FfiResult<P2pPeerEvent> {
        let core = self.core.clone();
        let cancel = self.cancel.clone();
        let event = self
            .runtime
            .run_local(move || async move {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => Err(mp_sdk_core::SdkError::operation_cancelled()),
                    event = async { core.lock().await.next().await } => event,
                }
            })
            .await??;
        let (state, peer) = match event {
            CorePeerEvent::Found(peer) => (P2pPeerState::Found, peer),
            CorePeerEvent::Lost(peer) => (P2pPeerState::Lost, peer),
        };
        Ok(P2pPeerEvent {
            state,
            peer: peer.into(),
        })
    }

    /// Cancels current and later waits on this subscription.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

/// Authenticated direct connection to a native peer.
pub struct P2pConnection {
    #[cfg(feature = "p2p-iroh")]
    core: Arc<mp_sdk_core::p2p::P2pConnection>,
    #[cfg(feature = "p2p-iroh")]
    runtime: InstanceRuntime,
}

impl P2pConnection {
    /// Sends encrypted bytes, returning the actual direct or mailbox route.
    pub async fn send(&self, encrypted_payload: Vec<u8>) -> FfiResult<P2pSendReceipt> {
        #[cfg(feature = "p2p-iroh")]
        {
            use mp_sdk_core::p2p::P2pDelivery as CoreDelivery;
            let core = self.core.clone();
            let receipt = self
                .runtime
                .run_local(move || async move { core.send(encrypted_payload).await })
                .await??;
            let delivery = match receipt.delivery {
                CoreDelivery::Sent => P2pDelivery::Sent,
                CoreDelivery::Queued => P2pDelivery::Queued,
            };
            Ok(P2pSendReceipt {
                trace_id: receipt.trace_id,
                delivery,
            })
        }
        #[cfg(not(feature = "p2p-iroh"))]
        {
            let _ = encrypted_payload;
            Err(SdkError::feature_not_supported())
        }
    }
}

/// Pending encrypted mailbox item and the sender recorded by the gateway.
pub struct P2pMailboxItem {
    pub item_id: String,
    pub trace_id: String,
    pub sender_account_id: i64,
    pub sender_device_id: i64,
    pub payload_type: i32,
    pub encrypted_payload: Vec<u8>,
    pub encrypted_file_refs: Vec<String>,
    pub created_at: i64,
    pub expires_at: i64,
}

/// Confirmation results for the exact received batch.
pub struct P2pMailboxAcknowledgement {
    pub deleted_item_ids: Vec<String>,
    pub missing_item_ids: Vec<String>,
}

/// Device-scoped pending mailbox items until the application confirms processing.
pub struct P2pMailboxBatch {
    core: Arc<CoreMailboxBatch>,
    runtime: InstanceRuntime,
}

impl P2pMailboxBatch {
    /// Returns the count of pending items in this batch.
    pub fn received(&self) -> u32 {
        self.core.received() as u32
    }

    /// Returns encrypted items and metadata for application processing.
    pub fn items(&self) -> Vec<P2pMailboxItem> {
        self.core
            .items()
            .iter()
            .map(|item| P2pMailboxItem {
                item_id: item.item_id.clone(),
                trace_id: item.trace_id.clone(),
                sender_account_id: item.sender_account_id,
                sender_device_id: item.sender_device_id,
                payload_type: item.payload_type,
                encrypted_payload: item.encrypted_payload.clone(),
                encrypted_file_refs: item.encrypted_file_refs.clone(),
                created_at: item.created_at,
                expires_at: item.expires_at,
            })
            .collect()
    }

    /// Acknowledges the processed batch after rechecking the current device.
    pub async fn acknowledge(&self) -> FfiResult<P2pMailboxAcknowledgement> {
        let core = self.core.clone();
        let receipt = self
            .runtime
            .run_local(move || async move { core.acknowledge().await })
            .await??;
        Ok(P2pMailboxAcknowledgement {
            deleted_item_ids: receipt.deleted_item_ids,
            missing_item_ids: receipt.missing_item_ids,
        })
    }
}
