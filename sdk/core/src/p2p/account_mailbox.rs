//! Offline P2P mailbox access through a confirmed Wire2 account connection.

use std::{collections::HashSet, sync::Arc};

use im_protocol::{
    protocol::{
        P2pCallSignal, P2pMailboxAckDeleteRequest, P2pMailboxAckDeleteResponse, P2pMailboxItem,
        P2pMailboxPullRequest, P2pPayloadTypeValue, UpdateP2pCallStateCtor,
    },
    wire2::SessionHandle,
};
use prost::Message;

use crate::{
    errors::{Result, SdkError},
    im::session_rpc::SessionRpcTransport,
    wire2_config::EnvelopeSyncScope,
};

use super::{
    account_call::matches_call_link,
    call_events::{project_signal, project_terminal},
    mailbox_sync::{acknowledge_mailbox, pull_mailbox},
    P2pDeviceTarget, Wire2P2pCallEvent,
};

const MAX_MAILBOX_BATCH: u16 = 500;

/// Pending device data that the caller explicitly acknowledges after processing.
pub struct Wire2P2pMailboxBatch {
    rpc: Arc<dyn SessionRpcTransport>,
    scope: EnvelopeSyncScope,
    link: Option<SessionHandle>,
    account_id: i64,
    device_id: i64,
    items: Vec<P2pMailboxItem>,
}

impl Wire2P2pMailboxBatch {
    /// Pulls from the confirmed device for the requested account.
    pub(crate) async fn pull(
        rpc: Arc<dyn SessionRpcTransport>,
        account_id: i64,
        limit: u16,
    ) -> Result<Self> {
        if !(1..=MAX_MAILBOX_BATCH).contains(&limit) {
            return Err(SdkError::InvalidInput("invalid P2P mailbox limit".into()));
        }
        let scope = rpc
            .envelope_sync_scope()
            .filter(|scope| scope.app_id > 0 && scope.account_user_id() == Some(account_id))
            .ok_or_else(invalid_scope)?;
        let device_id = scope
            .device_ref
            .strip_prefix("dev_")
            .and_then(|device| device.parse::<i64>().ok())
            .filter(|device| *device > 0)
            .ok_or_else(invalid_scope)?;
        let link = rpc.wire2_sync_session();
        let response = pull_mailbox(
            rpc.as_ref(),
            P2pMailboxPullRequest {
                app_id: scope.app_id,
                account_id,
                device_id,
                limit: i32::from(limit),
                include_call_state: true,
                ..Default::default()
            },
        )
        .await;
        require_scope(rpc.as_ref(), &scope, link.as_ref())?;
        let response = response?;
        let matches_target =
            |app, account, device| (app, account, device) == (scope.app_id, account_id, device_id);
        if response.items.len() > usize::from(limit)
            || response.next_cursor.as_ref().is_some_and(|cursor| {
                !matches_target(cursor.app_id, cursor.account_id, cursor.device_id)
            })
        {
            return Err(invalid_response());
        }
        let mut ids = HashSet::with_capacity(response.items.len());
        for item in &response.items {
            if !matches_target(item.app_id, item.target_account_id, item.target_device_id)
                || item.item_id.trim().is_empty()
                || item.item_id.len() > 128
                || !ids.insert(item.item_id.as_str())
            {
                return Err(invalid_response());
            }
        }
        tracing::debug!(received = response.items.len(), "pulled Wire2 P2P mailbox");
        Ok(Self {
            rpc,
            scope,
            link,
            account_id,
            device_id,
            items: response.items,
        })
    }

    /// Returns pending items without confirming them on the server.
    pub fn items(&self) -> &[P2pMailboxItem] {
        &self.items
    }

    /// Reads a call event from this device's original pending batch.
    pub fn call_event(&self, item_id: &str) -> Result<Option<Wire2P2pCallEvent>> {
        let link = self.link.as_ref().ok_or_else(invalid_scope)?;
        require_scope(self.rpc.as_ref(), &self.scope, Some(link))?;
        let item = self
            .items
            .iter()
            .find(|item| item.item_id == item_id)
            .ok_or_else(|| {
                SdkError::InvalidInput("call event is not in this mailbox batch".into())
            })?;
        let local = P2pDeviceTarget::new(self.scope.app_id, self.account_id, self.device_id);
        decode_call_item(&local, item)
    }

    /// Confirms only the caller's successfully processed items.
    pub async fn acknowledge(&self, item_ids: &[String]) -> Result<P2pMailboxAckDeleteResponse> {
        require_scope(self.rpc.as_ref(), &self.scope, self.link.as_ref())?;
        if item_ids.is_empty() {
            return Ok(P2pMailboxAckDeleteResponse::default());
        }
        let mut available: HashSet<_> = self
            .items
            .iter()
            .map(|item| item.item_id.as_str())
            .collect();
        if !item_ids.iter().all(|item| available.remove(item.as_str())) {
            return Err(SdkError::InvalidInput(
                "invalid P2P mailbox acknowledgement IDs".into(),
            ));
        }

        let receipt = acknowledge_mailbox(
            self.rpc.as_ref(),
            P2pMailboxAckDeleteRequest {
                app_id: self.scope.app_id,
                account_id: self.account_id,
                device_id: self.device_id,
                item_ids: item_ids.to_vec(),
            },
        )
        .await;
        require_scope(self.rpc.as_ref(), &self.scope, self.link.as_ref())?;
        let receipt = receipt?;
        let mut expected: HashSet<_> = item_ids.iter().map(String::as_str).collect();
        if !receipt
            .deleted_item_ids
            .iter()
            .chain(&receipt.missing_item_ids)
            .all(|item| expected.remove(item.as_str()))
            || !expected.is_empty()
        {
            return Err(invalid_response());
        }
        tracing::debug!(
            confirmed = item_ids.len(),
            "confirmed Wire2 P2P mailbox items"
        );
        Ok(receipt)
    }
}

/// Checks that the inner message agrees with the device-addressed mailbox envelope.
fn decode_call_item(
    local: &P2pDeviceTarget,
    item: &P2pMailboxItem,
) -> Result<Option<Wire2P2pCallEvent>> {
    let event = match P2pPayloadTypeValue::try_from(item.payload_type) {
        Ok(P2pPayloadTypeValue::P2pPayloadCallSignal) => {
            let signal = P2pCallSignal::decode(item.encrypted_payload.as_slice())
                .map_err(|_| invalid_response())?;
            if (signal.sender_account_id, signal.sender_device_id)
                != (item.sender_account_id, item.sender_device_id)
                || signal.created_at != item.created_at
            {
                return Err(invalid_response());
            }
            project_signal(local, &signal).map(Wire2P2pCallEvent::Signal)
        }
        Ok(P2pPayloadTypeValue::P2pPayloadCallState) => {
            let notice = UpdateP2pCallStateCtor::decode(item.encrypted_payload.as_slice())
                .map_err(|_| invalid_response())?;
            if notice.date != item.created_at
                || item.sender_account_id <= 0
                || item.sender_device_id <= 0
                || !notice
                    .targets
                    .iter()
                    .filter_map(|target| target.peer.as_ref())
                    .any(|peer| {
                        let device = (peer.account_id, peer.device_id);
                        device == (local.account_id, local.device_id)
                            || device == (item.sender_account_id, item.sender_device_id)
                    })
            {
                return Err(invalid_response());
            }
            project_terminal(local.app_id, &notice)
        }
        _ => return Ok(None),
    };
    event.map(Some).ok_or_else(invalid_response)
}

/// Rechecks the authenticated identity before using pending device data or a receipt.
fn require_scope(
    rpc: &dyn SessionRpcTransport,
    scope: &EnvelopeSyncScope,
    link: Option<&SessionHandle>,
) -> Result<()> {
    let active = match link {
        Some(link) => matches_call_link(rpc, scope, link),
        None => rpc.envelope_sync_scope().as_ref() == Some(scope),
    };
    if active {
        Ok(())
    } else {
        Err(invalid_scope())
    }
}

/// Reports a disconnected or replaced device without exposing the identity.
fn invalid_scope() -> SdkError {
    SdkError::Auth("P2P mailbox requires the confirmed Wire2 device".into())
}

/// Reports a malformed or cross-device response without exposing its data.
fn invalid_response() -> SdkError {
    SdkError::SerializationError("invalid Wire2 P2P mailbox response".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::P2pCallSignalTypeValue;

    /// Refuses mailbox signals with different embedded coordinates or timestamps.
    #[test]
    fn should_match_the_call_signal_to_its_authenticated_mailbox_envelope() {
        let local = P2pDeviceTarget::new(7, 8, 9_007_199_254_740_995);
        let signal = P2pCallSignal {
            call_id: "call-test".into(),
            app_id: local.app_id,
            sender_account_id: 41,
            sender_device_id: 42,
            target_account_id: local.account_id,
            target_device_id: local.device_id,
            signal_type: P2pCallSignalTypeValue::P2pCallSignalOffer as i32,
            encrypted_signal: vec![0, 128, 255],
            created_at: 1_700_000_000_000,
        };
        let mut item = P2pMailboxItem {
            app_id: local.app_id,
            sender_account_id: signal.sender_account_id,
            sender_device_id: signal.sender_device_id,
            target_account_id: local.account_id,
            target_device_id: local.device_id,
            payload_type: P2pPayloadTypeValue::P2pPayloadCallSignal as i32,
            encrypted_payload: signal.encode_to_vec(),
            created_at: signal.created_at,
            ..Default::default()
        };
        assert!(
            matches!(decode_call_item(&local, &item), Ok(Some(Wire2P2pCallEvent::Signal(decoded)))
            if decoded.target_device_id == local.device_id && decoded.encrypted_signal == signal.encrypted_signal)
        );
        item.sender_device_id += 1;
        assert!(decode_call_item(&local, &item).is_err());
        item.sender_device_id -= 1;
        item.created_at += 1;
        assert!(decode_call_item(&local, &item).is_err());
        item.payload_type = P2pPayloadTypeValue::P2pPayloadEncryptedMessage as i32;
        assert!(matches!(decode_call_item(&local, &item), Ok(None)));
    }
}
