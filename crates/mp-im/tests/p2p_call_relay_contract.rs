#![cfg(feature = "redis-cache")]

use std::sync::Arc;

use im_protocol::{
    protocol::{uk_update, UpdateP2pCallStateCtor},
    server::{InMemoryServerStorage, MessageServer, ServerConfig},
};
use mp_im::p2p::call::{relay::GatewayCallRelay, P2pCallRelay};
use tokio::sync::RwLock;

struct ScopedCluster;

#[async_trait::async_trait]
impl P2pCallRelay for ScopedCluster {
    /// Attests only the scoped recipient in this fixture.
    async fn is_online(&self, app: i64, account: i64, device: i64) -> bool {
        (app, account, device) == (11, 22, 33)
    }

    /// Accepts only the original recipient, deadline and update.
    async fn send(
        &self,
        app: i64,
        account: i64,
        device: i64,
        expires: i64,
        update: uk_update::Kind,
    ) -> bool {
        self.is_online(app, account, device).await
            && expires == 1_800_000_000_000
            && matches!(update, uk_update::Kind::UpdateP2pCallState(_))
    }
}

/// RPCs keep using the same relay while clusters attach and detach their transport.
#[tokio::test]
async fn should_restore_local_call_routing_when_cluster_is_detached() {
    let server = Arc::new(RwLock::new(MessageServer::new(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
    )));
    let relay = GatewayCallRelay::new(server);
    let local = relay.local();
    assert!(!relay.is_online(11, 22, 33).await);

    relay.set_cluster(Some(Arc::new(ScopedCluster)));
    assert!(relay.is_online(11, 22, 33).await);
    assert!(!relay.is_online(12, 22, 33).await);
    assert!(!local.is_online(11, 22, 33).await);
    assert!(
        relay
            .send(
                11,
                22,
                33,
                1_800_000_000_000,
                uk_update::Kind::UpdateP2pCallState(UpdateP2pCallStateCtor::default())
            )
            .await
    );

    relay.set_cluster(None);
    assert!(!relay.is_online(11, 22, 33).await);
    assert!(Arc::ptr_eq(&local, &relay.local()));
}
