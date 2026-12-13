//! SDK P2P subsystem foundation.
//!
//! This module owns the SDK-side P2P service facade, device identity,
//! storage contracts, and transport contracts. Real iroh transport and E2EE
//! integration are implemented in later phases behind these boundaries.

mod account_call;
mod account_mailbox;
#[cfg(feature = "updates")]
mod app_client;
pub mod call;
mod call_directory;
mod call_events;
#[cfg(not(target_arch = "wasm32"))]
mod certificate_identity;
pub mod clipboard;
pub mod config;
pub mod discovery;
pub mod e2ee;
pub mod endpoint;
pub mod events;
pub mod file;
pub mod group;
pub mod identity;
pub mod inbound;
pub mod mailbox_sync;
pub mod message;
pub mod protocol;
pub mod route;
pub mod service;
pub mod storage;
pub mod sync_space;
pub mod transport;

pub use account_call::Wire2P2pCall;
pub use account_mailbox::Wire2P2pMailboxBatch;
#[cfg(feature = "updates")]
pub use app_client::{P2pClient, P2pDiscoveredPeer};
#[cfg(all(feature = "updates", feature = "p2p-iroh", not(target_arch = "wasm32")))]
pub use app_client::{P2pConnection, P2pDelivery, P2pReceivedMessage, P2pSendReceipt};
#[cfg(all(feature = "updates", not(target_arch = "wasm32")))]
pub use app_client::{P2pMailboxBatch, P2pPeerEvent, P2pPeerSubscription};
pub use call::{
    record_p2p_call_media_commands_json, P2pCallAction, P2pCallMachine, P2pCallMediaCommand,
    P2pCallMediaCommandJson, P2pCallMediaRecorderJsonRequest, P2pCallMediaRecorderJsonResponse,
    P2pCallSignalCodec, P2pCallSignalKind, P2pCallSignalPayload, P2pCallSignalingMode,
    P2pCallTransition, P2pMediaEngineAdapter, P2pMediaEngineKind, P2pMediaEngineProfile,
    P2pPlatformCallSignal, P2pPlatformCallSignalJson, P2pRecordingMediaEngineAdapter,
};
pub use call_directory::{
    Wire2CallDevice, Wire2CallDeviceKey, Wire2CallDirectory, Wire2CallKeyPublication,
    Wire2RelayCallEndpoint,
};
pub(crate) use call_events::CallPushEvents;
pub use call_events::{Wire2P2pCallEvent, Wire2P2pCallEvents};
#[cfg(not(target_arch = "wasm32"))]
pub use certificate_identity::P2pCertificateIdentity;
pub use clipboard::{
    clipboard_payload_to_sync_item, fingerprint_clipboard_payload, is_duplicate_clipboard_payload,
    P2pClipboardFingerprint, P2pClipboardPayload, P2pClipboardPayloadKind, P2pClipboardProvider,
    P2pClipboardSyncPolicy,
};
pub use config::P2pConfig;
pub use discovery::{
    decode_discovery_packet, discovery_event_to_sdk_update_json, discovery_event_to_uk_updates,
    encode_discovery_packet, P2pDiscoveryBackend, P2pDiscoveryBackendEvent, P2pDiscoveryCache,
    P2pDiscoveryCacheEvent, P2pDiscoveryConfig, P2pDiscoveryPeer, P2pDiscoveryPeerKey,
    P2pDiscoveryService, P2pSdkLocalUpdate, DISCOVERY_PACKET_MAGIC,
};
pub use e2ee::{
    MockP2pE2eeBridge, P2pDeviceTarget, P2pE2eeBridge, P2pPreKeyBundle, P2pPreKeyBundleSource,
    P2pPreKeyResolveMode, P2pPreKeyResolver,
};
pub use endpoint::P2pEndpointInfo;
pub use events::P2pEvent;
pub use file::{
    P2pEncryptedFileManifest, P2pFileSendRecord, P2pFileSendStatus, P2pFileTransferController,
};
pub use identity::{P2pLocalIdentity, P2pPeerId};
pub use inbound::{P2pInboundEnvelopeDispatcher, P2pInboundMessage};
pub use mailbox_sync::{P2pMailboxSyncConfig, P2pMailboxSyncService, P2pMailboxSyncSummary};
pub use message::{P2pFanoutPlanner, P2pFanoutTask};
pub use protocol::{
    P2pInboundProtocolDispatcher, P2pInboundProtocolEvent, P2pInboundProtocolEventHandler,
    P2pInboundProtocolHandleResult, P2pInboundProtocolHandleStatus, P2pInboundProtocolMessage,
};
pub use route::{
    P2pRouteAttempt, P2pRouteCandidate, P2pRouteDecision, P2pRouteFinalState, P2pRoutePlanner,
    P2pRouteValue,
};
pub use service::{P2pServerState, P2pService};
pub use storage::{
    MemoryP2pStorage, P2pCallSignalRecord, P2pCallSignalType, P2pCallState, P2pCallStateRecord,
    P2pCallTarget, P2pConversationSummary, P2pDevicePeer, P2pMailboxCursor, P2pMailboxStore,
    P2pMessageRecord, P2pPeerType, P2pStorage,
};
pub use sync_space::{P2pSyncItem, P2pSyncItemKind, P2pSyncItemStatus, P2pSyncSpace};
#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
pub use transport::IrohNativeP2pTransport;
pub use transport::{
    MockP2pTransport, P2pDeliveryAck, P2pTransport, P2pTransportCapability, P2pTransportEnvelope,
};
