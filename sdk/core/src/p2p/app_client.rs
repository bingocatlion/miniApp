//! P2P discovery scoped to an approved application launch.

use crate::{app_session::AppSession, SdkError, SdkResult};

use super::P2pPeerId;

#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
mod direct;
#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
pub use direct::{P2pConnection, P2pDelivery, P2pReceivedMessage, P2pSendReceipt};
#[cfg(not(target_arch = "wasm32"))]
mod mailbox;
#[cfg(not(target_arch = "wasm32"))]
pub use mailbox::P2pMailboxBatch;
#[cfg(not(target_arch = "wasm32"))]
mod peer_events;
#[cfg(not(target_arch = "wasm32"))]
pub use peer_events::{P2pPeerEvent, P2pPeerSubscription};

/// An online peer discovered by the authenticated platform gateway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pDiscoveredPeer {
    /// The app, account, device, and endpoint returned by the gateway.
    pub id: P2pPeerId,
    /// The registered device name.
    pub display_name: String,
    /// Whether this device belongs to the current account.
    pub same_user: bool,
}

/// P2P access for the current application binding and launch ticket.
#[derive(Clone)]
pub struct P2pClient {
    #[cfg(not(target_arch = "wasm32"))]
    session: AppSession,
    #[cfg(target_arch = "wasm32")]
    _private: (),
}

impl AppSession {
    /// Checks this launch's P2P grant before creating its peer client.
    pub fn p2p(&self) -> SdkResult<P2pClient> {
        #[cfg(target_arch = "wasm32")]
        {
            Err(web_disabled())
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.require_capability("p2p")?;
            Ok(P2pClient {
                session: self.clone(),
            })
        }
    }
}

impl P2pClient {
    /// Starts a certified native listener and publishes it to the application directory.
    #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
    pub async fn listen(&self) -> SdkResult<P2pPeerId> {
        Ok(self.session.listen_p2p().await?.peer)
    }

    /// Lists online devices in the current Wire2 application, excluding the local device.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn discover(&self) -> SdkResult<Vec<P2pDiscoveredPeer>> {
        use crate::im::group::SessionRpcTransport;
        use im_protocol::{
            protocol::{ApiMethodId, P2pPeerListRequest, P2pPeerListResponse},
            wire2::auth::device_ref,
        };
        use prost::Message;

        let (transport, scope) = self.wire_context().await?;
        let account = scope.account_user_id().ok_or_else(invalid_peer_list)?;
        let request = P2pPeerListRequest {
            app_id: scope.app_id,
            account_id: 0,
            online_only: true,
        };
        tracing::debug!(
            app_id = scope.app_id,
            "discovering online application peers"
        );
        let result = transport
            .call_with_response(ApiMethodId::ApiP2pPeerlist as i32, request.encode_to_vec())
            .await;
        self.session.require_capability("p2p")?;
        let response = result.map_err(SdkError::into_host_error)?;
        let response =
            P2pPeerListResponse::decode(response.as_slice()).map_err(|_| invalid_peer_list())?;
        let mut peers = Vec::with_capacity(response.peers.len());
        for peer in response.peers {
            let endpoint = peer.endpoint.ok_or_else(invalid_peer_list)?;
            if peer.app_id != scope.app_id
                || peer.account_id <= 0
                || peer.device_id <= 0
                || endpoint.endpoint_id.is_empty()
            {
                return Err(invalid_peer_list());
            }
            let same_user = peer.account_id == account;
            if same_user && device_ref(peer.device_id) == scope.device_ref {
                continue;
            }
            peers.push(P2pDiscoveredPeer {
                id: P2pPeerId::new(
                    scope.app_id,
                    peer.account_id,
                    peer.device_id,
                    endpoint.endpoint_id,
                ),
                display_name: peer.device_name,
                same_user,
            });
        }
        tracing::debug!(
            app_id = scope.app_id,
            peers = peers.len(),
            "application peers discovered"
        );
        Ok(peers)
    }

    /// Reports that the Web SDK does not provide platform peer discovery.
    #[cfg(target_arch = "wasm32")]
    pub async fn discover(&self) -> SdkResult<Vec<P2pDiscoveredPeer>> {
        Err(web_disabled())
    }

    /// Gets the current approved Wire2 device without accepting scope from the caller.
    #[cfg(not(target_arch = "wasm32"))]
    async fn wire_context(
        &self,
    ) -> SdkResult<(
        crate::im::group::ProtocolClientRpcTransport,
        crate::im::transport::wire2::EnvelopeSyncScope,
    )> {
        use crate::im::group::{ProtocolClientRpcTransport, SessionRpcTransport};

        self.session.require_capability("p2p")?;
        let im = self.session.im().await?;
        let transport = ProtocolClientRpcTransport::from_runtime(im.runtime()?);
        let scope = transport
            .envelope_sync_scope()
            .ok_or_else(|| SdkError::NetworkError("application IM connection closed".into()))?;
        Ok((transport, scope))
    }
}

/// Reports an invalid or cross-application peer response without logging peer details.
#[cfg(not(target_arch = "wasm32"))]
fn invalid_peer_list() -> SdkError {
    SdkError::SerializationError("invalid application peer discovery response".into())
}

/// Reports the native-only capability on the Web SDK.
#[cfg(target_arch = "wasm32")]
fn web_disabled() -> SdkError {
    SdkError::Api {
        code: 9012,
        message: "platform P2P is unavailable on the Web SDK".into(),
    }
}
