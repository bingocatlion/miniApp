use crate::errors::{Result, SdkError};
use crate::p2p::storage::{
    P2pCallStore, P2pMailboxCursorStore, P2pMessageStore, P2pPeerStore, P2pSyncSpaceStore,
    P2pTaskStore,
};
use crate::p2p::{
    P2pCallSignalRecord, P2pCallSignalType, P2pCallState, P2pCallStateRecord, P2pCallTarget,
    P2pConversationSummary, P2pFileSendStatus, P2pFileTransferController, P2pInboundMessage,
    P2pMailboxCursor, P2pMessageRecord, P2pPeerType, P2pSyncItem, P2pSyncItemKind,
    P2pSyncItemStatus, P2pSyncSpace,
};
use im_protocol::protocol::{
    uk_update, uk_updates, P2pCallDeviceTarget as ProtocolP2pCallDeviceTarget,
    P2pCallSignal as ProtocolP2pCallSignal, P2pCallSignalTypeValue,
    P2pDevicePeer as ProtocolP2pDevicePeer,
    P2pDiscoveryAdvertisement as ProtocolP2pDiscoveryAdvertisement,
    P2pDiscoveryCapability as ProtocolP2pDiscoveryCapability, P2pPayloadTypeValue,
    P2pSyncItem as ProtocolP2pSyncItem, P2pSyncItemStateValue,
    P2pTransportEnvelope as ProtocolP2pTransportEnvelope, UkUpdate, UkUpdates,
};
use prost::Message;

/// Decoded im-protocol update payload received through the P2P inbound path.
#[derive(Debug, Clone, PartialEq)]
pub struct P2pInboundProtocolMessage {
    pub trace_id: String,
    pub updates: UkUpdates,
}

/// P2P-specific protocol event extracted from im-protocol update containers.
#[derive(Debug, Clone, PartialEq)]
pub enum P2pInboundProtocolEvent {
    PeerOnline {
        account_id: i64,
        device_id: i64,
        date: i64,
    },
    PeerOffline {
        account_id: i64,
        device_id: i64,
        date: i64,
        reason: String,
    },
    EncryptedMessage {
        envelope: ProtocolP2pTransportEnvelope,
    },
    FileProgress {
        transfer_id: String,
        trace_id: String,
        completed_bytes: i64,
        total_bytes: i64,
        state: String,
    },
    SyncItemChanged {
        item: ProtocolP2pSyncItem,
    },
    MailboxSynced {
        app_id: i64,
        account_id: i64,
        device_id: i64,
        pulled_count: i64,
        acked_count: i64,
        date: i64,
    },
    CallState {
        call_id: String,
        state: String,
        targets: Vec<ProtocolP2pCallDeviceTarget>,
        date: i64,
    },
    CallSignal {
        signal: ProtocolP2pCallSignal,
    },
    PeerDiscovered {
        advertisement: ProtocolP2pDiscoveryAdvertisement,
        date: i64,
    },
    PeerExpired {
        peer: ProtocolP2pDevicePeer,
        date: i64,
        reason: String,
    },
    EndpointChanged {
        old_peer: ProtocolP2pDevicePeer,
        new_peer: ProtocolP2pDevicePeer,
        date: i64,
    },
    PeerCapabilityChanged {
        peer: ProtocolP2pDevicePeer,
        capability: ProtocolP2pDiscoveryCapability,
        date: i64,
    },
}

/// Handler outcome for one inbound P2P protocol event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pInboundProtocolHandleResult {
    pub event_name: String,
    pub status: P2pInboundProtocolHandleStatus,
    pub detail: Option<String>,
}

/// Whether an inbound P2P protocol event was applied to SDK state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P2pInboundProtocolHandleStatus {
    Handled,
    Ignored,
}

/// Applies extracted P2P protocol events to SDK Core state boundaries.
///
/// This handler intentionally handles only events with an existing SDK storage
/// contract. Unsupported events return `Ignored` so follow-up work remains
/// visible instead of being silently treated as complete.
pub struct P2pInboundProtocolEventHandler<S> {
    store: S,
    handled_at: u64,
    local_account_id: Option<i64>,
}

impl<S> P2pInboundProtocolEventHandler<S> {
    /// Create a protocol event handler backed by SDK P2P storage.
    pub fn new(store: S) -> Self {
        Self {
            store,
            handled_at: 0,
            local_account_id: None,
        }
    }

    /// Set the timestamp used when applying events that do not carry one.
    pub fn with_handled_at(mut self, handled_at: u64) -> Self {
        self.handled_at = handled_at;
        self
    }

    /// Set the local account used when deriving P2P conversation ownership.
    pub fn with_local_account_id(mut self, local_account_id: i64) -> Self {
        self.local_account_id = Some(local_account_id);
        self
    }
}

impl<S> P2pInboundProtocolEventHandler<S>
where
    S: P2pTaskStore
        + P2pMessageStore
        + P2pMailboxCursorStore
        + P2pSyncSpaceStore
        + P2pCallStore
        + P2pPeerStore
        + Clone,
{
    /// Handle extracted inbound P2P protocol events in order.
    pub async fn handle_events(
        &self,
        events: &[P2pInboundProtocolEvent],
    ) -> Result<Vec<P2pInboundProtocolHandleResult>> {
        let mut results = Vec::with_capacity(events.len());
        for event in events {
            results.push(self.handle_event(event).await?);
        }
        Ok(results)
    }

    async fn handle_event(
        &self,
        event: &P2pInboundProtocolEvent,
    ) -> Result<P2pInboundProtocolHandleResult> {
        match event {
            P2pInboundProtocolEvent::EncryptedMessage { envelope } => {
                let handled_at = self.handled_at.min(i64::MAX as u64) as i64;
                let local_account_id = self.local_account_id.unwrap_or(envelope.target_account_id);
                let peer_account_id = if envelope.sender_account_id == local_account_id {
                    envelope.target_account_id
                } else {
                    envelope.sender_account_id
                };
                let conversation_id = private_conversation_id(peer_account_id);
                let record = P2pMessageRecord {
                    app_id: envelope.app_id,
                    conversation_id: conversation_id.clone(),
                    peer_type: P2pPeerType::Private,
                    trace_id: envelope.trace_id.clone(),
                    sender_account_id: envelope.sender_account_id,
                    sender_device_id: envelope.sender_device_id,
                    target_account_id: envelope.target_account_id,
                    target_device_id: envelope.target_device_id,
                    payload_type: envelope.payload_type,
                    route: envelope.route,
                    encrypted_payload: envelope.encrypted_payload.clone(),
                    encrypted_file_refs: envelope.encrypted_file_refs.clone(),
                    created_at: envelope.created_at,
                    received_at: handled_at,
                    ttl_seconds: envelope.ttl_seconds,
                };
                self.store.store_p2p_message(record).await?;
                self.store
                    .upsert_p2p_conversation(P2pConversationSummary {
                        app_id: envelope.app_id,
                        account_id: local_account_id,
                        conversation_id,
                        peer_type: P2pPeerType::Private,
                        peer_account_id,
                        latest_trace_id: envelope.trace_id.clone(),
                        latest_created_at: envelope.created_at,
                        updated_at: handled_at,
                        unread_count: 1,
                    })
                    .await?;
                Ok(P2pInboundProtocolHandleResult::handled(
                    "encrypted_message",
                    Some("stored".to_string()),
                ))
            }
            P2pInboundProtocolEvent::FileProgress {
                transfer_id,
                completed_bytes,
                total_bytes,
                ..
            } => {
                let controller = P2pFileTransferController::new(self.store.clone());
                let completed = (*completed_bytes).max(0) as u64;
                let total = (*total_bytes).max(0) as u64;
                if completed > total {
                    return Err(SdkError::InvalidInput(format!(
                        "p2p file progress exceeds total bytes: transfer_id={transfer_id}"
                    )));
                }
                controller
                    .update_progress(transfer_id, completed, self.handled_at)
                    .await?;
                Ok(P2pInboundProtocolHandleResult::handled(
                    "file_progress",
                    Some(if completed == total {
                        format!("{:?}", P2pFileSendStatus::Completed)
                    } else {
                        format!("{:?}", P2pFileSendStatus::Sending)
                    }),
                ))
            }
            P2pInboundProtocolEvent::SyncItemChanged { item } => {
                let sync_item = map_protocol_sync_item(item)?;
                let space = P2pSyncSpace {
                    app_id: sync_item.app_id,
                    account_id: sync_item.account_id,
                    space_id: sync_item.space_id.clone(),
                    name: sync_item.space_id.clone(),
                    version: sync_item.version,
                    created_at: sync_item.created_at,
                    updated_at: sync_item.updated_at,
                };
                self.store.upsert_sync_space(space).await?;
                self.store.upsert_sync_item(sync_item).await?;
                Ok(P2pInboundProtocolHandleResult::handled(
                    "sync_item_changed",
                    Some("stored".to_string()),
                ))
            }
            P2pInboundProtocolEvent::MailboxSynced {
                app_id,
                account_id,
                device_id,
                pulled_count,
                acked_count,
                date,
            } => {
                if *pulled_count < 0 || *acked_count < 0 || *date < 0 {
                    return Err(SdkError::invalid_input(
                        "p2p mailbox synced event contains negative cursor fields",
                    ));
                }
                let cursor = P2pMailboxCursor {
                    app_id: *app_id,
                    account_id: *account_id,
                    device_id: *device_id,
                    pulled_count: *pulled_count as u64,
                    acked_count: *acked_count as u64,
                    updated_at: *date as u64,
                };
                self.store.upsert_mailbox_cursor(cursor).await?;
                Ok(P2pInboundProtocolHandleResult::handled(
                    "mailbox_synced",
                    Some("stored".to_string()),
                ))
            }
            P2pInboundProtocolEvent::CallState {
                call_id,
                state,
                targets,
                date,
            } => {
                if call_id.is_empty() || *date < 0 {
                    return Err(SdkError::invalid_input(
                        "p2p call state event contains invalid scope",
                    ));
                }
                let record = P2pCallStateRecord {
                    app_id: self.store.app_id(),
                    call_id: call_id.clone(),
                    state: call_state_from_protocol(state),
                    targets: map_protocol_call_targets(call_id, self.store.app_id(), targets),
                    updated_at: *date as u64,
                };
                self.store.upsert_call_state(record).await?;
                Ok(P2pInboundProtocolHandleResult::handled(
                    "call_state",
                    Some("stored".to_string()),
                ))
            }
            P2pInboundProtocolEvent::CallSignal { signal } => {
                let record = map_protocol_call_signal(signal)?;
                self.store.store_call_signal(record).await?;
                Ok(P2pInboundProtocolHandleResult::handled(
                    "call_signal",
                    Some("stored".to_string()),
                ))
            }
            _ => Ok(P2pInboundProtocolHandleResult::ignored(
                protocol_event_name(event),
                Some("no SDK Core handler registered yet".to_string()),
            )),
        }
    }
}

impl P2pInboundProtocolHandleResult {
    fn handled(event_name: &str, detail: Option<String>) -> Self {
        Self {
            event_name: event_name.to_string(),
            status: P2pInboundProtocolHandleStatus::Handled,
            detail,
        }
    }

    fn ignored(event_name: &str, detail: Option<String>) -> Self {
        Self {
            event_name: event_name.to_string(),
            status: P2pInboundProtocolHandleStatus::Ignored,
            detail,
        }
    }
}

/// Decodes decrypted P2P payload bytes into im-protocol update containers.
///
/// Transport and E2EE layers stay opaque to IM semantics. This dispatcher is
/// the first boundary where decrypted bytes are treated as protocol data.
#[derive(Debug, Default, Clone)]
pub struct P2pInboundProtocolDispatcher;

impl P2pInboundProtocolDispatcher {
    /// Decode the inbound plaintext payload as an im-protocol `UkUpdates`.
    pub fn decode_updates(&self, inbound: &P2pInboundMessage) -> Result<P2pInboundProtocolMessage> {
        let updates = UkUpdates::decode(inbound.plaintext_payload.as_slice()).map_err(|err| {
            SdkError::Parse(format!(
                "failed to decode p2p inbound payload as UkUpdates: {err}"
            ))
        })?;

        Ok(P2pInboundProtocolMessage {
            trace_id: inbound.trace_id.clone(),
            updates,
        })
    }

    /// Extract P2P-specific events from decoded im-protocol update containers.
    pub fn extract_p2p_events(
        &self,
        decoded: &P2pInboundProtocolMessage,
    ) -> Vec<P2pInboundProtocolEvent> {
        match decoded.updates.kind.as_ref() {
            Some(uk_updates::Kind::Updates(updates)) => {
                extract_from_updates(updates.updates.iter())
            }
            Some(uk_updates::Kind::UpdatesCombined(updates)) => {
                extract_from_updates(updates.updates.iter())
            }
            Some(uk_updates::Kind::UpdateShort(update_short)) => update_short
                .update
                .as_ref()
                .and_then(extract_from_update)
                .into_iter()
                .collect(),
            _ => Vec::new(),
        }
    }
}

fn extract_from_updates<'a>(
    updates: impl Iterator<Item = &'a UkUpdate>,
) -> Vec<P2pInboundProtocolEvent> {
    updates.filter_map(extract_from_update).collect()
}

fn extract_from_update(update: &UkUpdate) -> Option<P2pInboundProtocolEvent> {
    match update.kind.as_ref()? {
        uk_update::Kind::UpdateP2pPeerOnline(update) => {
            let peer = update.peer.as_ref();
            Some(P2pInboundProtocolEvent::PeerOnline {
                account_id: peer.map(|peer| peer.account_id).unwrap_or_default(),
                device_id: peer.map(|peer| peer.device_id).unwrap_or_default(),
                date: update.date,
            })
        }
        uk_update::Kind::UpdateP2pPeerOffline(update) => {
            let peer = update.peer.as_ref();
            Some(P2pInboundProtocolEvent::PeerOffline {
                account_id: peer.map(|peer| peer.account_id).unwrap_or_default(),
                device_id: peer.map(|peer| peer.device_id).unwrap_or_default(),
                date: update.date,
                reason: update.reason.clone(),
            })
        }
        uk_update::Kind::UpdateP2pEncryptedMessage(update) => update
            .envelope
            .clone()
            .map(|envelope| P2pInboundProtocolEvent::EncryptedMessage { envelope }),
        uk_update::Kind::UpdateP2pFileProgress(update) => {
            Some(P2pInboundProtocolEvent::FileProgress {
                transfer_id: update.transfer_id.clone(),
                trace_id: update.trace_id.clone(),
                completed_bytes: update.completed_bytes,
                total_bytes: update.total_bytes,
                state: update.state.clone(),
            })
        }
        uk_update::Kind::UpdateP2pSyncItemChanged(update) => update
            .item
            .clone()
            .map(|item| P2pInboundProtocolEvent::SyncItemChanged { item }),
        uk_update::Kind::UpdateP2pMailboxSynced(update) => {
            Some(P2pInboundProtocolEvent::MailboxSynced {
                app_id: update.app_id,
                account_id: update.account_id,
                device_id: update.device_id,
                pulled_count: update.pulled_count,
                acked_count: update.acked_count,
                date: update.date,
            })
        }
        uk_update::Kind::UpdateP2pCallState(update) => Some(P2pInboundProtocolEvent::CallState {
            call_id: update.call_id.clone(),
            state: update.state.clone(),
            targets: update.targets.clone(),
            date: update.date,
        }),
        uk_update::Kind::UpdateP2pCallSignal(update) => update
            .signal
            .clone()
            .map(|signal| P2pInboundProtocolEvent::CallSignal { signal }),
        uk_update::Kind::UpdateP2pPeerDiscovered(update) => {
            update.advertisement.clone().map(|advertisement| {
                P2pInboundProtocolEvent::PeerDiscovered {
                    advertisement,
                    date: update.date,
                }
            })
        }
        uk_update::Kind::UpdateP2pPeerExpired(update) => {
            update
                .peer
                .clone()
                .map(|peer| P2pInboundProtocolEvent::PeerExpired {
                    peer,
                    date: update.date,
                    reason: update.reason.clone(),
                })
        }
        uk_update::Kind::UpdateP2pEndpointChanged(update) => {
            match (update.old_peer.clone(), update.new_peer.clone()) {
                (Some(old_peer), Some(new_peer)) => {
                    Some(P2pInboundProtocolEvent::EndpointChanged {
                        old_peer,
                        new_peer,
                        date: update.date,
                    })
                }
                _ => None,
            }
        }
        uk_update::Kind::UpdateP2pPeerCapabilityChanged(update) => {
            match (update.peer.clone(), update.capability.clone()) {
                (Some(peer), Some(capability)) => {
                    Some(P2pInboundProtocolEvent::PeerCapabilityChanged {
                        peer,
                        capability,
                        date: update.date,
                    })
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn protocol_event_name(event: &P2pInboundProtocolEvent) -> &'static str {
    match event {
        P2pInboundProtocolEvent::PeerOnline { .. } => "peer_online",
        P2pInboundProtocolEvent::PeerOffline { .. } => "peer_offline",
        P2pInboundProtocolEvent::EncryptedMessage { .. } => "encrypted_message",
        P2pInboundProtocolEvent::FileProgress { .. } => "file_progress",
        P2pInboundProtocolEvent::SyncItemChanged { .. } => "sync_item_changed",
        P2pInboundProtocolEvent::MailboxSynced { .. } => "mailbox_synced",
        P2pInboundProtocolEvent::CallState { .. } => "call_state",
        P2pInboundProtocolEvent::CallSignal { .. } => "call_signal",
        P2pInboundProtocolEvent::PeerDiscovered { .. } => "peer_discovered",
        P2pInboundProtocolEvent::PeerExpired { .. } => "peer_expired",
        P2pInboundProtocolEvent::EndpointChanged { .. } => "endpoint_changed",
        P2pInboundProtocolEvent::PeerCapabilityChanged { .. } => "peer_capability_changed",
    }
}

fn private_conversation_id(peer_account_id: i64) -> String {
    format!("p2p:private:{peer_account_id}")
}

fn map_protocol_sync_item(item: &ProtocolP2pSyncItem) -> Result<P2pSyncItem> {
    if item.app_id < 0
        || item.account_id <= 0
        || item.item_id.is_empty()
        || item.space_id.is_empty()
    {
        return Err(SdkError::invalid_input(
            "p2p sync item changed event has invalid scope",
        ));
    }
    Ok(P2pSyncItem {
        app_id: item.app_id,
        account_id: item.account_id,
        space_id: item.space_id.clone(),
        item_id: item.item_id.clone(),
        kind: sync_item_kind_from_payload(item.payload_type),
        status: sync_item_status_from_state(item.state),
        content_type: "application/octet-stream".to_string(),
        encrypted_payload: item.encrypted_payload.clone(),
        file_refs: item.encrypted_file_refs.clone(),
        version: item.version.max(1) as u64,
        source_device_id: 1,
        target_device_ids: Vec::new(),
        created_at: item.created_at.max(0) as u64,
        updated_at: item.updated_at.max(0) as u64,
    })
}

fn sync_item_kind_from_payload(payload_type: i32) -> P2pSyncItemKind {
    match P2pPayloadTypeValue::try_from(payload_type).ok() {
        Some(P2pPayloadTypeValue::P2pPayloadFileManifest)
        | Some(P2pPayloadTypeValue::P2pPayloadFileChunk) => P2pSyncItemKind::File,
        Some(P2pPayloadTypeValue::P2pPayloadSyncItem)
        | Some(P2pPayloadTypeValue::P2pPayloadClipboard) => P2pSyncItemKind::CustomBytes,
        _ => P2pSyncItemKind::CustomBytes,
    }
}

fn sync_item_status_from_state(state: i32) -> P2pSyncItemStatus {
    match P2pSyncItemStateValue::try_from(state).ok() {
        Some(P2pSyncItemStateValue::P2pSyncItemFailed) => P2pSyncItemStatus::Failed,
        Some(P2pSyncItemStateValue::P2pSyncItemLocal)
        | Some(P2pSyncItemStateValue::P2pSyncItemSending) => P2pSyncItemStatus::Pending,
        Some(P2pSyncItemStateValue::P2pSyncItemSent)
        | Some(P2pSyncItemStateValue::P2pSyncItemReceived) => P2pSyncItemStatus::Synced,
        None => P2pSyncItemStatus::Pending,
    }
}

fn call_state_from_protocol(state: &str) -> P2pCallState {
    match state {
        "outgoing" => P2pCallState::Outgoing,
        "ringing" => P2pCallState::Ringing,
        "connecting" => P2pCallState::Connecting,
        "connected" => P2pCallState::Connected,
        "rejected" => P2pCallState::Rejected,
        "ended" | "hangup" => P2pCallState::Ended,
        "failed" | "timeout" => P2pCallState::Failed,
        _ => P2pCallState::Unknown,
    }
}

fn call_signal_type_from_protocol(signal_type: i32) -> P2pCallSignalType {
    match P2pCallSignalTypeValue::try_from(signal_type).ok() {
        Some(P2pCallSignalTypeValue::P2pCallSignalOffer) => P2pCallSignalType::Offer,
        Some(P2pCallSignalTypeValue::P2pCallSignalAnswer) => P2pCallSignalType::Answer,
        Some(P2pCallSignalTypeValue::P2pCallSignalIce) => P2pCallSignalType::Ice,
        Some(P2pCallSignalTypeValue::P2pCallSignalRenegotiate) => P2pCallSignalType::Renegotiate,
        Some(P2pCallSignalTypeValue::P2pCallSignalControl) => P2pCallSignalType::Control,
        Some(P2pCallSignalTypeValue::P2pCallSignalHangup) => P2pCallSignalType::Hangup,
        _ => P2pCallSignalType::Unknown,
    }
}

/// Converts wire device targets into the local call store's model.
pub(super) fn map_protocol_call_targets(
    call_id: &str,
    fallback_app_id: i64,
    targets: &[ProtocolP2pCallDeviceTarget],
) -> Vec<P2pCallTarget> {
    targets
        .iter()
        .filter_map(|target| {
            let peer = target.peer.as_ref()?;
            Some(P2pCallTarget {
                call_id: call_id.to_string(),
                app_id: if peer.app_id > 0 {
                    peer.app_id
                } else {
                    fallback_app_id
                },
                account_id: peer.account_id,
                device_id: peer.device_id,
                route: target.route,
            })
        })
        .collect()
}

pub(super) fn map_protocol_call_signal(
    signal: &ProtocolP2pCallSignal,
) -> Result<P2pCallSignalRecord> {
    if signal.app_id < 0
        || signal.call_id.is_empty()
        || signal.sender_account_id <= 0
        || signal.sender_device_id <= 0
        || signal.target_account_id <= 0
        || signal.target_device_id <= 0
        || signal.encrypted_signal.is_empty()
        || signal.created_at < 0
    {
        return Err(SdkError::invalid_input(
            "p2p call signal event contains invalid scope or payload",
        ));
    }
    Ok(P2pCallSignalRecord {
        app_id: signal.app_id,
        call_id: signal.call_id.clone(),
        sender_account_id: signal.sender_account_id,
        sender_device_id: signal.sender_device_id,
        target_account_id: signal.target_account_id,
        target_device_id: signal.target_device_id,
        signal_type: call_signal_type_from_protocol(signal.signal_type),
        encrypted_signal: signal.encrypted_signal.clone(),
        created_at: signal.created_at as u64,
    })
}
