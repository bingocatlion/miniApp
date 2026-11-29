//! At-least-once delivery from the bound application's device mailbox.

use std::collections::HashSet;

use im_protocol::protocol::{
    P2pMailboxAckDeleteRequest, P2pMailboxAckDeleteResponse, P2pMailboxItem, P2pMailboxPullRequest,
};

use super::P2pClient;
use crate::{
    im::group::ProtocolClientRpcTransport,
    p2p::{
        mailbox_sync::{acknowledge_mailbox, pull_mailbox},
        P2pDeviceTarget,
    },
    SdkError, SdkResult,
};

/// A device-scoped batch that can be confirmed after the application handles its items.
pub struct P2pMailboxBatch {
    client: P2pClient,
    target: P2pDeviceTarget,
    items: Vec<P2pMailboxItem>,
}

impl P2pClient {
    /// Pulls this device's pending items. Unconfirmed items are returned on later pulls.
    pub async fn mailbox_sync(&self, limit: Option<u16>) -> SdkResult<P2pMailboxBatch> {
        let (transport, target) = self.mailbox_context().await?;
        let reply = pull_mailbox(
            &transport,
            P2pMailboxPullRequest {
                app_id: target.app_id,
                account_id: target.account_id,
                device_id: target.device_id,
                cursor: String::new(),
                limit: i32::from(limit.unwrap_or_default()),
                include_call_state: false,
            },
        )
        .await;
        self.session.require_capability("p2p")?;
        let items = reply?.items;
        let mut ids = HashSet::with_capacity(items.len());
        for item in &items {
            if item.app_id != target.app_id
                || item.target_account_id != target.account_id
                || item.target_device_id != target.device_id
                || item.item_id.is_empty()
                || item.item_id.len() > 128
                || !ids.insert(item.item_id.as_str())
            {
                return Err(invalid_mailbox_reply());
            }
        }
        tracing::debug!(
            app_id = target.app_id,
            received = items.len(),
            "application P2P mailbox pulled"
        );
        Ok(P2pMailboxBatch {
            client: self.clone(),
            target,
            items,
        })
    }

    /// Resolves the mailbox address from the current authenticated Wire2 identity.
    async fn mailbox_context(&self) -> SdkResult<(ProtocolClientRpcTransport, P2pDeviceTarget)> {
        let (transport, scope) = self.wire_context().await?;
        let invalid =
            || SdkError::AuthenticationError("invalid application P2P mailbox scope".into());
        let account_id = scope.account_user_id().ok_or_else(invalid)?;
        let device_id = scope
            .device_ref
            .strip_prefix("dev_")
            .and_then(|value| value.parse().ok())
            .filter(|&id| id > 0)
            .ok_or_else(invalid)?;
        Ok((
            transport,
            P2pDeviceTarget::new(scope.app_id, account_id, device_id),
        ))
    }
}

impl P2pMailboxBatch {
    /// Returns how many pending items were received.
    pub fn received(&self) -> usize {
        self.items.len()
    }

    /// Borrows the encrypted payloads and metadata for application processing.
    pub fn items(&self) -> &[P2pMailboxItem] {
        &self.items
    }

    /// Confirms only this batch's items after processing and leaves other items pending.
    pub async fn acknowledge(&self) -> SdkResult<P2pMailboxAckDeleteResponse> {
        self.client.session.require_capability("p2p")?;
        if self.items.is_empty() {
            return Ok(P2pMailboxAckDeleteResponse::default());
        }
        let (transport, current) = self.client.mailbox_context().await?;
        if current != self.target {
            return Err(SdkError::AuthenticationError(
                "application P2P mailbox device changed".into(),
            ));
        }
        let receipt = acknowledge_mailbox(
            &transport,
            P2pMailboxAckDeleteRequest {
                app_id: current.app_id,
                account_id: current.account_id,
                device_id: current.device_id,
                item_ids: self.items.iter().map(|item| item.item_id.clone()).collect(),
            },
        )
        .await;
        self.client.session.require_capability("p2p")?;
        let receipt = receipt?;
        let mut expected: HashSet<_> = self
            .items
            .iter()
            .map(|item| item.item_id.as_str())
            .collect();
        for id in receipt
            .deleted_item_ids
            .iter()
            .chain(&receipt.missing_item_ids)
        {
            if !expected.remove(id.as_str()) {
                return Err(invalid_mailbox_reply());
            }
        }
        if !expected.is_empty() {
            return Err(invalid_mailbox_reply());
        }
        Ok(receipt)
    }
}

/// Reports an inconsistent mailbox response without disclosing message data.
fn invalid_mailbox_reply() -> SdkError {
    SdkError::SerializationError("invalid application P2P mailbox response".into())
}
