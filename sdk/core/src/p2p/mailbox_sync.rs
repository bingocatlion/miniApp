use std::sync::Arc;

use im_protocol::protocol::{
    ApiMethodId, P2pCallSignalTypeValue, P2pMailboxAckDeleteRequest, P2pMailboxAckDeleteResponse,
    P2pMailboxItem, P2pMailboxPullRequest, P2pMailboxPullResponse, P2pPayloadTypeValue,
    UpdateP2pCallStateCtor,
};
use prost::Message;

use crate::errors::{Result, SdkError};
use crate::group_channel_session::SessionRpcTransport;
use crate::p2p::protocol::map_protocol_call_targets;
use crate::p2p::storage::{P2pCallStore, P2pMailboxCursorStore, P2pMessageStore};
use crate::p2p::{
    P2pCallSignalRecord, P2pCallSignalType, P2pCallState, P2pCallStateRecord,
    P2pConversationSummary, P2pMailboxCursor, P2pMessageRecord, P2pPeerType,
};

/// Device-scoped mailbox pull configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pMailboxSyncConfig {
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
    pub limit: i32,
    pub now_ms: u64,
}

/// Result summary for one mailbox pull/ack transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pMailboxSyncSummary {
    pub pulled_count: u64,
    pub acked_count: u64,
    pub deleted_item_ids: Vec<String>,
    pub missing_item_ids: Vec<String>,
}

/// Pulls P2P mailbox envelopes from server, persists them locally, then ack-deletes them.
pub struct P2pMailboxSyncService<S> {
    rpc: Arc<dyn SessionRpcTransport>,
    storage: S,
    config: P2pMailboxSyncConfig,
}

/// Pulls a device's mailbox using the supplied authenticated session.
pub(super) async fn pull_mailbox(
    rpc: &dyn SessionRpcTransport,
    request: P2pMailboxPullRequest,
) -> Result<P2pMailboxPullResponse> {
    let raw = rpc
        .call_with_response(
            ApiMethodId::ApiP2pMailboxpull as i32,
            request.encode_to_vec(),
        )
        .await?;
    P2pMailboxPullResponse::decode(raw.as_slice())
        .map_err(|err| SdkError::Serialization(err.to_string()))
}

/// Confirms completed mailbox items using the same authenticated device scope.
pub(super) async fn acknowledge_mailbox(
    rpc: &dyn SessionRpcTransport,
    request: P2pMailboxAckDeleteRequest,
) -> Result<P2pMailboxAckDeleteResponse> {
    let raw = rpc
        .call_with_response(
            ApiMethodId::ApiP2pMailboxackdelete as i32,
            request.encode_to_vec(),
        )
        .await?;
    P2pMailboxAckDeleteResponse::decode(raw.as_slice())
        .map_err(|err| SdkError::Serialization(err.to_string()))
}

impl<S> P2pMailboxSyncService<S> {
    pub fn new(
        rpc: Arc<dyn SessionRpcTransport>,
        storage: S,
        config: P2pMailboxSyncConfig,
    ) -> Self {
        Self {
            rpc,
            storage,
            config,
        }
    }
}

impl<S> P2pMailboxSyncService<S>
where
    S: P2pMessageStore + P2pMailboxCursorStore + P2pCallStore,
{
    /// Run one mailbox sync transaction. Ack is sent only after local persistence succeeds.
    pub async fn sync_once(&self) -> Result<P2pMailboxSyncSummary> {
        self.validate_config()?;
        let cursor = self
            .storage
            .get_mailbox_cursor(self.config.account_id, self.config.device_id)
            .await?;
        let cursor_value = cursor
            .as_ref()
            .map(|value| value.updated_at.to_string())
            .unwrap_or_default();
        let pull_response = self.pull(cursor_value).await?;
        if pull_response.items.is_empty() {
            self.upsert_cursor(0, 0).await?;
            return Ok(P2pMailboxSyncSummary {
                pulled_count: 0,
                acked_count: 0,
                deleted_item_ids: Vec::new(),
                missing_item_ids: Vec::new(),
            });
        }

        for item in &pull_response.items {
            self.persist_mailbox_item(item).await?;
        }

        let item_ids = pull_response
            .items
            .iter()
            .map(|item| item.item_id.clone())
            .collect::<Vec<_>>();
        let ack = self.ack_delete(item_ids).await?;
        let pulled_count = pull_response.items.len() as u64;
        let acked_count = ack.deleted_item_ids.len() as u64;
        self.upsert_cursor(pulled_count, acked_count).await?;

        Ok(P2pMailboxSyncSummary {
            pulled_count,
            acked_count,
            deleted_item_ids: ack.deleted_item_ids,
            missing_item_ids: ack.missing_item_ids,
        })
    }

    fn validate_config(&self) -> Result<()> {
        if self.config.app_id <= 0 {
            return Err(SdkError::invalid_input("app_id must be positive"));
        }
        if self.config.account_id <= 0 {
            return Err(SdkError::invalid_input("account_id must be positive"));
        }
        if self.config.device_id <= 0 {
            return Err(SdkError::invalid_input("device_id must be positive"));
        }
        Ok(())
    }

    async fn pull(&self, cursor: String) -> Result<P2pMailboxPullResponse> {
        let request = P2pMailboxPullRequest {
            app_id: self.config.app_id,
            account_id: self.config.account_id,
            device_id: self.config.device_id,
            cursor,
            limit: self.config.limit,
            include_call_state: true,
        };
        pull_mailbox(self.rpc.as_ref(), request).await
    }

    async fn ack_delete(&self, item_ids: Vec<String>) -> Result<P2pMailboxAckDeleteResponse> {
        let request = P2pMailboxAckDeleteRequest {
            app_id: self.config.app_id,
            account_id: self.config.account_id,
            device_id: self.config.device_id,
            item_ids,
        };
        acknowledge_mailbox(self.rpc.as_ref(), request).await
    }

    async fn upsert_cursor(&self, pulled_count: u64, acked_count: u64) -> Result<()> {
        self.storage
            .upsert_mailbox_cursor(P2pMailboxCursor {
                app_id: self.config.app_id,
                account_id: self.config.account_id,
                device_id: self.config.device_id,
                pulled_count,
                acked_count,
                updated_at: self.config.now_ms,
            })
            .await
    }

    async fn persist_mailbox_item(&self, item: &P2pMailboxItem) -> Result<()> {
        self.validate_mailbox_item(item)?;
        if item.payload_type == P2pPayloadTypeValue::P2pPayloadCallSignal as i32 {
            return self.persist_call_signal_item(item).await;
        }
        if item.payload_type == P2pPayloadTypeValue::P2pPayloadCallState as i32 {
            return self.persist_call_state_item(item).await;
        }

        let peer_account_id = if item.sender_account_id == self.config.account_id {
            item.target_account_id
        } else {
            item.sender_account_id
        };
        let conversation_id = private_conversation_id(peer_account_id);
        self.storage
            .store_p2p_message(P2pMessageRecord {
                app_id: item.app_id,
                conversation_id: conversation_id.clone(),
                peer_type: P2pPeerType::Private,
                trace_id: item.trace_id.clone(),
                sender_account_id: item.sender_account_id,
                sender_device_id: item.sender_device_id,
                target_account_id: item.target_account_id,
                target_device_id: item.target_device_id,
                payload_type: item.payload_type,
                route: item.route,
                encrypted_payload: item.encrypted_payload.clone(),
                encrypted_file_refs: item.encrypted_file_refs.clone(),
                created_at: item.created_at,
                received_at: self.config.now_ms.min(i64::MAX as u64) as i64,
                ttl_seconds: ttl_seconds(item.created_at, item.expires_at),
            })
            .await?;
        self.storage
            .upsert_p2p_conversation(P2pConversationSummary {
                app_id: item.app_id,
                account_id: self.config.account_id,
                conversation_id,
                peer_type: P2pPeerType::Private,
                peer_account_id,
                latest_trace_id: item.trace_id.clone(),
                latest_created_at: item.created_at,
                updated_at: self.config.now_ms.min(i64::MAX as u64) as i64,
                unread_count: 1,
            })
            .await
    }

    async fn persist_call_signal_item(&self, item: &P2pMailboxItem) -> Result<()> {
        let signal =
            im_protocol::protocol::P2pCallSignal::decode(item.encrypted_payload.as_slice())
                .map_err(|err| {
                    SdkError::Serialization(format!(
                        "failed to decode p2p mailbox call signal: {err}"
                    ))
                })?;
        self.validate_call_signal_item(item, &signal)?;
        self.storage
            .store_call_signal(P2pCallSignalRecord {
                app_id: signal.app_id,
                call_id: signal.call_id,
                sender_account_id: signal.sender_account_id,
                sender_device_id: signal.sender_device_id,
                target_account_id: signal.target_account_id,
                target_device_id: signal.target_device_id,
                signal_type: call_signal_type_from_protocol(signal.signal_type),
                encrypted_signal: signal.encrypted_signal,
                created_at: signal.created_at.min(i64::MAX) as u64,
            })
            .await
    }

    /// Applies a terminal notice to call storage before the normal mailbox acknowledgement.
    async fn persist_call_state_item(&self, item: &P2pMailboxItem) -> Result<()> {
        let update = UpdateP2pCallStateCtor::decode(item.encrypted_payload.as_slice())
            .map_err(|err| SdkError::Serialization(format!("decode mailbox call state: {err}")))?;
        let state = match update.state.as_str() {
            "rejected" => P2pCallState::Rejected,
            "ended" => P2pCallState::Ended,
            _ => {
                return Err(SdkError::invalid_input(
                    "mailbox call state must be terminal",
                ))
            }
        };
        if update.call_id.trim().is_empty()
            || update.date < 0
            || update.date != item.created_at
            || update.targets.iter().any(|target| {
                target.call_id != update.call_id
                    || target.peer.as_ref().is_none_or(|peer| {
                        peer.app_id != item.app_id || peer.account_id <= 0 || peer.device_id <= 0
                    })
            })
        {
            return Err(SdkError::invalid_input("invalid mailbox call state scope"));
        }
        let updated_at = update.date as u64;
        if self
            .storage
            .get_call_state(&update.call_id)
            .await?
            .is_some_and(|current| {
                current.updated_at > updated_at
                    || (current.updated_at == updated_at && current.state == state)
            })
        {
            return Ok(());
        }
        let targets = map_protocol_call_targets(&update.call_id, item.app_id, &update.targets);
        self.storage
            .upsert_call_state(P2pCallStateRecord {
                app_id: item.app_id,
                call_id: update.call_id,
                state,
                targets,
                updated_at,
            })
            .await
    }

    fn validate_call_signal_item(
        &self,
        item: &P2pMailboxItem,
        signal: &im_protocol::protocol::P2pCallSignal,
    ) -> Result<()> {
        if signal.app_id != item.app_id
            || signal.sender_account_id != item.sender_account_id
            || signal.sender_device_id != item.sender_device_id
            || signal.target_account_id != item.target_account_id
            || signal.target_device_id != item.target_device_id
        {
            return Err(SdkError::invalid_input(
                "p2p mailbox call signal scope does not match mailbox item",
            ));
        }
        if signal.call_id.trim().is_empty()
            || signal.encrypted_signal.is_empty()
            || signal.created_at < 0
        {
            return Err(SdkError::invalid_input(
                "p2p mailbox call signal contains invalid payload",
            ));
        }
        Ok(())
    }

    fn validate_mailbox_item(&self, item: &P2pMailboxItem) -> Result<()> {
        if item.app_id != self.config.app_id {
            return Err(SdkError::invalid_input(
                "p2p mailbox item app_id does not match sync config",
            ));
        }
        if item.target_account_id != self.config.account_id
            || item.target_device_id != self.config.device_id
        {
            return Err(SdkError::invalid_input(
                "p2p mailbox item target does not match sync device",
            ));
        }
        if item.item_id.trim().is_empty() {
            return Err(SdkError::invalid_input("p2p mailbox item_id is empty"));
        }
        if item.trace_id.trim().is_empty() {
            return Err(SdkError::invalid_input("p2p mailbox trace_id is empty"));
        }

        Ok(())
    }
}

fn private_conversation_id(peer_account_id: i64) -> String {
    format!("p2p:private:{peer_account_id}")
}

fn ttl_seconds(created_at: i64, expires_at: i64) -> i64 {
    if expires_at <= created_at {
        0
    } else {
        (expires_at - created_at) / 1000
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
