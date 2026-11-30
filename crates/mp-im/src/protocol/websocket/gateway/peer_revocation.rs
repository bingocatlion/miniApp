//! Adapts the standalone gateway's authenticated connections to peer revocation delivery.

use std::collections::BTreeMap;

use im_protocol::server::{online_registry::ConnectionContext, MessageServer, ServerStorage};
use tokio::sync::{broadcast, RwLock};
use uuid::Uuid;

use super::Wire2WebSocketGateway;
use crate::{
    envelope::rpc::PgPool,
    p2p::{
        peer_certificate::postgres::PeerCertificateStoreError,
        peer_revocation::{
            delivery::{run_peer_revocation_delivery, PeerRevocationHost},
            read_recent_events, P2pPeerRevocationEvent,
        },
    },
    tenancy,
};

struct StandalonePeerRevocationHost<'a, S: ServerStorage> {
    server: &'a RwLock<MessageServer<S>>,
    pool: PgPool,
    hosts: BTreeMap<i64, Uuid>,
}

#[async_trait::async_trait]
impl<S: ServerStorage + 'static> PeerRevocationHost for StandalonePeerRevocationHost<'_, S> {
    type Target = (Uuid, Vec<ConnectionContext>);
    type Error = Box<dyn std::error::Error + Send + Sync>;

    /// Captures pushable platform connections belonging to configured tenants and apps.
    async fn targets(&self) -> BTreeMap<i64, Self::Target> {
        let registry = self.server.read().await.online_registry().clone();
        let mut recipients = BTreeMap::new();
        for link in registry.pushable_platform_connections() {
            let Some(app) = link.app_id else { continue };
            let tenant = link
                .tenant_id
                .as_deref()
                .and_then(|id| Uuid::parse_str(id).ok());
            if let Some(tenant) = tenant.filter(|tenant| self.hosts.get(&app) == Some(tenant)) {
                let (_, links) = recipients
                    .entry(app)
                    .or_insert_with(|| (tenant, Vec::new()));
                links.push(link);
            }
        }
        recipients
    }

    /// Reads the app stream in the tenant already verified for its sockets.
    async fn read_page(
        &self,
        app: i64,
        (tenant, _): &Self::Target,
        after: i64,
    ) -> Result<Vec<P2pPeerRevocationEvent>, Self::Error> {
        let tenant = *tenant;
        let pool = self.pool.clone();
        let events = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            tenancy::run_for_tenant(&mut conn, tenant, |conn| {
                Ok::<_, PeerCertificateStoreError>(read_recent_events(conn, tenant, app, after)?)
            })
        })
        .await??;
        Ok(events)
    }

    /// Sends a recipient-specific expiry update to each authorized local connection.
    async fn deliver(&self, (_, links): &Self::Target, event: &P2pPeerRevocationEvent) -> usize {
        let mut delivered = 0;
        let server = self.server.read().await;
        for link in links {
            if let Some(account) = link.user_id {
                let result = server
                    .send_update_to_connection(
                        account,
                        &link.connection_id,
                        event.update_for(account),
                    )
                    .await;
                delivered += usize::from(result.is_ok());
            }
        }
        delivered
    }
}

impl<S: ServerStorage + 'static> Wire2WebSocketGateway<S> {
    /// Polls the revocation outbox while this node serves authenticated business sockets.
    pub async fn run_peer_revocation_delivery(
        &self,
        pool: PgPool,
        hosts: BTreeMap<i64, Uuid>,
        shutdown: broadcast::Receiver<()>,
    ) {
        let host = StandalonePeerRevocationHost {
            server: &self.server,
            pool,
            hosts,
        };
        run_peer_revocation_delivery(&host, shutdown).await;
    }
}
