//! Certified direct connections for a bound native application.

use std::{sync::Arc, time::Duration};

use im_protocol::protocol::{
    ApiMethodId, P2pMailboxItem, P2pMailboxItemStateValue, P2pMailboxPutBatchRequest,
    P2pMailboxPutBatchResponse, P2pPayloadTypeValue, P2pPeerGetEndpointRequest,
    P2pPeerGetEndpointResponse, P2pRouteValue,
};
use prost::Message;
use tokio_util::task::AbortOnDropHandle;

use super::{AppSession, P2pClient, P2pPeerId, SdkError, SdkResult};
use crate::{
    im::{app_runtime::P2pListenerHandle, group::SessionRpcTransport},
    p2p::{
        transport::iroh_native::IrohPeerConnection, P2pDevicePeer, P2pEndpointInfo,
        P2pTransportEnvelope,
    },
};

const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const DIRECT_SEND_TIMEOUT: Duration = Duration::from_secs(15);
const MAILBOX_LIFETIME_MS: i64 = 24 * 60 * 60 * 1000;

/// A direct link authenticated for the current application launch.
pub struct P2pConnection {
    session: AppSession,
    listener: P2pListenerHandle,
    peer: P2pPeerId,
    link: Arc<IrohPeerConnection>,
}

/// How the encrypted payload was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P2pDelivery {
    /// The peer's direct link acknowledged all bytes.
    Sent,
    /// Wire2 accepted the payload into the target device's mailbox.
    Queued,
}

/// A transport or mailbox receipt identifying the submitted payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pSendReceipt {
    /// Identifies the same encrypted payload across transport routes.
    pub trace_id: String,
    /// The route that accepted the payload.
    pub delivery: P2pDelivery,
}

/// An encrypted payload received from an authenticated device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pReceivedMessage {
    /// Trace identifier provided by the sender.
    pub trace_id: String,
    /// Iroh endpoint authenticated by the transport.
    pub endpoint_id: String,
    /// Platform account reference from the verified device certificate.
    pub user_ref: String,
    /// Platform device key reference from the verified device certificate.
    pub device_key_ref: String,
    /// Opaque encrypted bytes sent by the peer.
    pub encrypted_payload: Vec<u8>,
}

impl P2pClient {
    /// Resolves the current registry entry and verifies the peer before returning a direct link.
    pub async fn connect(&self, peer: &P2pPeerId) -> SdkResult<P2pConnection> {
        let sdk = self.session.require_capability("p2p")?;
        let (transport, scope) = self.wire_context().await?;
        if peer.app_id != scope.app_id
            || peer.account_id <= 0
            || peer.device_id <= 0
            || peer.endpoint_id.is_empty()
            || peer.endpoint_id.len() > 128
        {
            return Err(SdkError::InvalidInput(
                "invalid application P2P peer".into(),
            ));
        }
        let request = P2pPeerGetEndpointRequest {
            app_id: scope.app_id,
            account_id: peer.account_id,
            device_id: peer.device_id,
        };
        let result = transport
            .call_with_response(
                ApiMethodId::ApiP2pPeergetendpoint as i32,
                request.encode_to_vec(),
            )
            .await;
        self.session.require_capability("p2p")?;
        let response = result.map_err(SdkError::into_host_error)?;
        let response = P2pPeerGetEndpointResponse::decode(response.as_slice())
            .map_err(|_| SdkError::SerializationError("invalid application P2P endpoint".into()))?;
        let endpoint = response
            .endpoint
            .filter(|_| response.online)
            .ok_or_else(|| SdkError::NetworkError("application P2P peer is offline".into()))?;
        if endpoint.endpoint_id != peer.endpoint_id {
            return Err(SdkError::NetworkError(
                "application P2P endpoint has changed".into(),
            ));
        }
        let target = P2pDevicePeer {
            app_id: scope.app_id,
            account_id: peer.account_id,
            device_id: peer.device_id,
            endpoint: P2pEndpointInfo {
                endpoint_id: endpoint.endpoint_id,
                endpoint_ticket: endpoint.endpoint_ticket,
                relay_url: endpoint.relay_url,
                direct_addrs: endpoint.direct_addrs,
                updated_at: endpoint.updated_at,
                web_relay_only: endpoint.web_relay_only,
            },
            device_name: String::new(),
            platform: String::new(),
        };
        let listener = self.session.listen_p2p().await?;
        let native = listener.transport.clone();
        tracing::debug!(
            app_id = scope.app_id,
            "connecting certified application peer"
        );
        let result = AbortOnDropHandle::new(sdk.runtime().spawn(async move {
            tokio::time::timeout(CONNECT_TIMEOUT, native.connect_peer(&target)).await
        }))
        .await;
        self.session.require_capability("p2p")?;
        listener.check_running()?;
        let link = result
            .map_err(|_| crate::SdkError::operation_cancelled())?
            .map_err(|_| crate::SdkError::timeout())?
            .map_err(SdkError::into_host_error)?;
        Ok(P2pConnection {
            session: self.session.clone(),
            listener,
            peer: peer.clone(),
            link: Arc::new(link),
        })
    }

    /// Drains encrypted messages addressed to this listener and attributes their certificate identity.
    pub async fn receive(&self) -> SdkResult<Vec<P2pReceivedMessage>> {
        let listener = self.session.listen_p2p().await?;
        listener.check_running()?;
        let mut messages = Vec::new();
        for item in listener.transport.drain_peer_envelopes() {
            let envelope = item.envelope;
            if envelope.version != 1
                || envelope.app_id != listener.peer.app_id
                || envelope.target_account_id != listener.peer.account_id
                || envelope.target_device_id != listener.peer.device_id
                || envelope.payload_type != P2pPayloadTypeValue::P2pPayloadEncryptedMessage as i32
                || envelope.encrypted_payload.len() > MAX_PAYLOAD_BYTES
                || item.user_ref.is_empty()
                || item.device_key_ref.is_empty()
            {
                tracing::debug!("discarded invalid application P2P envelope");
                continue;
            }
            messages.push(P2pReceivedMessage {
                trace_id: envelope.trace_id,
                endpoint_id: item.endpoint_id,
                user_ref: item.user_ref,
                device_key_ref: item.device_key_ref,
                encrypted_payload: envelope.encrypted_payload,
            });
        }
        self.session.require_capability("p2p")?;
        listener.check_running()?;
        Ok(messages)
    }
}

impl P2pConnection {
    /// Sends at most 64 KiB of encrypted payload, falling back to the device mailbox on link loss.
    pub async fn send(&self, encrypted_payload: Vec<u8>) -> SdkResult<P2pSendReceipt> {
        let sdk = self.session.require_capability("p2p")?;
        self.listener.check_running()?;
        if encrypted_payload.len() > MAX_PAYLOAD_BYTES {
            return Err(SdkError::InvalidInput(
                "application P2P payload exceeds 64 KiB".into(),
            ));
        }
        let local = &self.listener.peer;
        let envelope = P2pTransportEnvelope {
            version: 1,
            app_id: local.app_id,
            trace_id: uuid::Uuid::now_v7().to_string(),
            sender_account_id: local.account_id,
            sender_device_id: local.device_id,
            target_account_id: self.peer.account_id,
            target_device_id: self.peer.device_id,
            payload_type: P2pPayloadTypeValue::P2pPayloadEncryptedMessage as i32,
            route: P2pRouteValue::P2pRouteDirect as i32,
            encrypted_payload,
            encrypted_file_refs: Vec::new(),
            created_at: crate::time::utc_now().timestamp_millis(),
            ttl_seconds: 120,
        };
        let link = self.link.clone();
        let direct = envelope.clone();
        let result = AbortOnDropHandle::new(sdk.runtime().spawn(async move {
            tokio::time::timeout(DIRECT_SEND_TIMEOUT, link.send(direct)).await
        }))
        .await
        .map_err(|_| crate::SdkError::operation_cancelled())?;
        self.session.require_capability("p2p")?;
        self.listener.check_running()?;
        match result {
            Ok(Ok(receipt)) => Ok(P2pSendReceipt {
                trace_id: receipt.trace_id,
                delivery: P2pDelivery::Sent,
            }),
            Ok(Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::ConnectionError(_),
                ..
            }))
            | Err(_) => self.enqueue_mailbox(envelope).await,
            Ok(Err(error)) => Err(error.into_host_error()),
        }
    }

    /// Submits the original ciphertext and trace through the authorized device mailbox.
    async fn enqueue_mailbox(&self, envelope: P2pTransportEnvelope) -> SdkResult<P2pSendReceipt> {
        let client = P2pClient {
            session: self.session.clone(),
        };
        let (transport, scope) = client.wire_context().await?;
        if scope.app_id != envelope.app_id
            || scope.account_user_id() != Some(envelope.sender_account_id)
            || scope.device_ref != im_protocol::wire2::auth::device_ref(envelope.sender_device_id)
        {
            return Err(SdkError::AuthenticationError(
                "application P2P sender changed".into(),
            ));
        }
        let trace_id = envelope.trace_id;
        let request = P2pMailboxPutBatchRequest {
            items: vec![P2pMailboxItem {
                item_id: trace_id.clone(),
                app_id: envelope.app_id,
                sender_account_id: envelope.sender_account_id,
                sender_device_id: envelope.sender_device_id,
                target_account_id: envelope.target_account_id,
                target_device_id: envelope.target_device_id,
                payload_type: envelope.payload_type,
                size_bytes: envelope.encrypted_payload.len() as i64,
                encrypted_payload: envelope.encrypted_payload,
                encrypted_file_refs: envelope.encrypted_file_refs,
                created_at: envelope.created_at,
                expires_at: envelope.created_at + MAILBOX_LIFETIME_MS,
                route: P2pRouteValue::P2pRouteMailbox as i32,
                delivery_state: P2pMailboxItemStateValue::P2pMailboxItemPending as i32,
                trace_id: trace_id.clone(),
            }],
        };
        tracing::debug!(
            app_id = scope.app_id,
            "queueing encrypted application P2P payload"
        );
        let reply = transport
            .call_with_response(
                ApiMethodId::ApiP2pMailboxputbatch as i32,
                request.encode_to_vec(),
            )
            .await;
        self.session.require_capability("p2p")?;
        let invalid = || SdkError::SerializationError("invalid P2P mailbox receipt".into());
        let reply = reply.map_err(SdkError::into_host_error)?;
        let receipt =
            P2pMailboxPutBatchResponse::decode(reply.as_slice()).map_err(|_| invalid())?;
        if !receipt.success
            || receipt.accepted_item_ids.as_slice() != std::slice::from_ref(&trace_id)
            || !receipt.rejected_item_ids.is_empty()
        {
            return Err(invalid());
        }
        Ok(P2pSendReceipt {
            trace_id,
            delivery: P2pDelivery::Queued,
        })
    }
}
