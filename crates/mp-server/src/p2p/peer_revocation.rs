//! Bounded cleanup of P2P peers with revoked platform device keys or certificates.

use crate::{
    db::DbPool,
    repository::{diesel_impl::TenantTx, RepositoryError},
    worker::{Clock, SystemClock, Worker, WorkerCtx, WorkerError, DEFAULT_BATCH_LIMIT},
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::{
    sql_query,
    sql_types::{BigInt, Bool, Text, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use im_protocol::protocol::{
    uk_update, uk_updates, P2pDevicePeer, UkUpdate, UkUpdates, UpdateP2pPeerExpiredCtor,
    UpdateShortCtor,
};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

use super::peer_certificate::{registered_certificate_is_active, PeerCertificateScope};

/// Maximum events loaded per app in one poll.
pub(crate) const DELIVERY_BATCH_LIMIT: usize = 256;

#[derive(QueryableByName)]
struct RemovedPeers {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

/// A recent host-scoped peer invalidation persisted with the deletion.
#[derive(QueryableByName)]
pub struct P2pPeerRevocationEvent {
    #[diesel(sql_type = BigInt)]
    pub id: i64,
    #[diesel(sql_type = BigInt)]
    pub app_id: i64,
    #[diesel(sql_type = BigInt)]
    pub account_id: i64,
    #[diesel(sql_type = BigInt)]
    pub device_id: i64,
    #[diesel(sql_type = BigInt)]
    pub date: i64,
}

impl P2pPeerRevocationEvent {
    /// Creates the SDK's existing peer expiry event without including endpoint credentials.
    pub fn update_for(&self, recipient_account: i64) -> UkUpdates {
        UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShort(UpdateShortCtor {
                date: i32::try_from(self.date).unwrap_or(i32::MAX),
                update: Some(UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pPeerExpired(
                        UpdateP2pPeerExpiredCtor {
                            peer: Some(P2pDevicePeer {
                                app_id: self.app_id,
                                account_id: self.account_id,
                                device_id: self.device_id,
                                same_user: self.account_id == recipient_account,
                                ..Default::default()
                            }),
                            date: self.date,
                            reason: "device_revoked".into(),
                        },
                    )),
                }),
            })),
        }
    }
}

/// Reads a bounded, sequenced batch for one app using that app's current tenant mapping.
pub async fn recent_revocations_for_app(
    pool: &DbPool,
    app_id: i64,
    after_id: i64,
) -> Result<Vec<P2pPeerRevocationEvent>, RepositoryError> {
    let pool = pool.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        TenantTx::run_for_app(&mut conn, app_id, |conn, tenant_id| {
            Ok(sql_query(
                "SELECT e.id, e.app_id, e.account_id, e.device_id,
                        floor(extract(epoch FROM e.created_at))::bigint AS date
                 FROM ab_im.p2p_peer_revocation_events e
                 WHERE e.app_id = $1 AND e.tenant_id = $2 AND e.id > $3
                   AND e.created_at >= now() - interval '5 minutes'
                   AND NOT EXISTS (
                       SELECT FROM ab_im.p2p_peers p
                       WHERE (p.tenant_id,p.app_id,p.account_id,p.device_id) =
                             (e.tenant_id,e.app_id,e.account_id,e.device_id)
                         AND p.expires_at > floor(extract(epoch FROM now())*1000)::bigint
                   )
                 ORDER BY e.id LIMIT $4",
            )
            .bind::<BigInt, _>(app_id)
            .bind::<diesel::sql_types::Uuid, _>(tenant_id)
            .bind::<BigInt, _>(after_id)
            .bind::<BigInt, _>(DELIVERY_BATCH_LIMIT as i64)
            .load(conn)?)
        })
    })
    .await
    .map_err(|_| RepositoryError::Internal("peer revocation reader failed".into()))?
}

type PeerCursor = (i64, i64, i64);

#[derive(QueryableByName)]
struct StoredPeer {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    account_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = Text)]
    certificate: String,
}

#[derive(QueryableByName)]
struct InvalidatedPeer {
    #[diesel(sql_type = Bool)]
    removed: bool,
}

/// Removes revoked device peers and their outdated certificates under a fenced IM lease.
pub struct P2pPeerRevocationWorker {
    clock: Arc<dyn Clock>,
    after: parking_lot::Mutex<Option<PeerCursor>>,
}

impl Default for P2pPeerRevocationWorker {
    /// Uses the platform clock for live certificate validity.
    fn default() -> Self {
        Self::with_clock(Arc::new(SystemClock))
    }
}

impl P2pPeerRevocationWorker {
    /// Checks committed certificates against the supplied clock.
    pub fn with_clock(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            after: parking_lot::Mutex::new(None),
        }
    }
}

/// Locks one keyset page in the order used by peer registration before inspecting its proofs.
fn read_certified_peers(
    conn: &mut PgConnection,
    after: Option<PeerCursor>,
    limit: usize,
) -> Result<Vec<StoredPeer>, RepositoryError> {
    let (app, account, device) = after.unwrap_or((i64::MIN, 0, 0));
    Ok(sql_query(
        "SELECT p.tenant_id, p.app_id, p.account_id, p.device_id, c.certificate
         FROM ab_im.p2p_peers p
         INNER JOIN ab_im.p2p_call_certificates c
           ON (c.tenant_id, c.app_id, c.account_id, c.device_id) =
              (p.tenant_id, p.app_id, p.account_id, p.device_id)
         WHERE (p.app_id, p.account_id, p.device_id) > ($1,$2,$3)
         ORDER BY p.app_id, p.account_id, p.device_id
         LIMIT $4 FOR UPDATE OF p,c SKIP LOCKED",
    )
    .bind::<BigInt, _>(app)
    .bind::<BigInt, _>(account)
    .bind::<BigInt, _>(device)
    .bind::<BigInt, _>(limit as i64)
    .load(conn)?)
}

/// Records the invalidation only if the exact proof checked by the worker is still current.
fn invalidate_peer(conn: &mut PgConnection, peer: &StoredPeer) -> Result<bool, RepositoryError> {
    let result = sql_query("SELECT mp_im.invalidate_p2p_peer_proof($1,$2,$3,$4,$5) AS removed")
        .bind::<SqlUuid, _>(peer.tenant_id)
        .bind::<BigInt, _>(peer.app_id)
        .bind::<BigInt, _>(peer.account_id)
        .bind::<BigInt, _>(peer.device_id)
        .bind::<Text, _>(&peer.certificate)
        .get_result::<InvalidatedPeer>(conn)?;
    Ok(result.removed)
}

/// Checks each saved certificate on the primary in the same fenced page transaction.
fn invalidate_stale_proofs(
    conn: &mut PgConnection,
    peers: &[StoredPeer],
    now: DateTime<Utc>,
) -> Result<usize, RepositoryError> {
    let mut removed = 0;
    for peer in peers {
        let scope = PeerCertificateScope {
            tenant: peer.tenant_id,
            app: peer.app_id,
            account: peer.account_id,
            device: peer.device_id,
        };
        let active = registered_certificate_is_active(conn, scope, &peer.certificate, now)
            .map_err(|error| {
                RepositoryError::Internal(format!("peer certificate status: {error}"))
            })?;
        if !active && invalidate_peer(conn, peer)? {
            removed += 1;
        }
    }
    Ok(removed)
}

#[async_trait]
impl Worker for P2pPeerRevocationWorker {
    /// Identifies the fleet-wide revocation cleanup lease.
    fn name(&self) -> &'static str {
        "p2p_peer_revocation"
    }

    /// Switches to the existing cross-tenant IM worker role for deletion.
    fn domain(&self) -> &'static str {
        "ab_im"
    }

    /// Checks for revoked device keys twice per 60-second discovery window.
    fn interval(&self) -> Duration {
        Duration::from_secs(30)
    }

    /// Drains bounded pages without sleeping between full pages of current proofs.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let after = *self.after.lock();
        let now = self.clock.now();
        let (handled, removed, next) = ctx
            .tx_blocking(move |conn| {
                let result = sql_query("SELECT mp_im.purge_revoked_p2p_peers($1) AS count")
                    .bind::<BigInt, _>(DEFAULT_BATCH_LIMIT as i64)
                    .get_result::<RemovedPeers>(conn)?;
                let removed_devices = result.count as usize;
                let remaining = DEFAULT_BATCH_LIMIT - removed_devices;
                if remaining == 0 {
                    return Ok((removed_devices, removed_devices, after));
                }
                let peers = read_certified_peers(conn, after, remaining)?;
                let next = if peers.len() == remaining {
                    peers.last().map(|p| (p.app_id, p.account_id, p.device_id))
                } else {
                    None
                };
                let removed = removed_devices + invalidate_stale_proofs(conn, &peers, now)?;
                Ok((removed_devices + peers.len(), removed, next))
            })
            .await?;
        *self.after.lock() = next;
        tracing::debug!(worker = ctx.name, removed, "revoked P2P peers cleaned");
        Ok(handled)
    }
}
