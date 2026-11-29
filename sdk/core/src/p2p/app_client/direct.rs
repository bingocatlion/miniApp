//! Certified direct connections for a bound native application.

use std::{sync::Arc, time::Duration};

use im_protocol::protocol::{
    ApiMethodId, P2pPayloadTypeValue, P2pPeerGetEndpointRequest, P2pPeerGetEndpointResponse,
    P2pRouteValue,
};
use prost::Message;
use tokio_util::task::AbortOnDropHandle;

use super::{AppSession, P2pClient, P2pPeerId, SdkError, SdkResult};
use crate::{
    im::{app_runtime::P2pListenerHandle, group::SessionRpcTransport},
    p2p::{
        transport::iroh_native::IrohPeerConnection, P2pDeliveryAck, P2pDevicePeer, P2pEndpointInfo,
        P2pTransportEnvelope,
    },
};

const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);

/// A direct link authenticated for the current application launch.
pub struct P2pConnection {
    session: AppSession,
    listener: P2pListenerHandle,
    peer: P2pPeerId,
    link: Arc<IrohPeerConnection>,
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
        let response = P2pPeerGetEndpointResponse::decode(result?.as_slice())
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
            .map_err(|_| SdkError::OperationCancelled)?
            .map_err(|_| SdkError::Timeout)??;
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
    /// Sends at most 64 KiB of encrypted payload and waits for the direct transport receipt.
    pub async fn send(&self, encrypted_payload: Vec<u8>) -> SdkResult<P2pDeliveryAck> {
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
        let result = AbortOnDropHandle::new(
            sdk.runtime()
                .spawn(async move { link.send(envelope).await }),
        )
        .await;
        self.session.require_capability("p2p")?;
        self.listener.check_running()?;
        Ok(result.map_err(|_| SdkError::OperationCancelled)??)
    }
}
