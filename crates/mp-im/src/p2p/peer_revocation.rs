//! Shared PostgreSQL peer revocation checks and Wire2 events.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use chrono::{DateTime, Utc};
use diesel::{
    sql_query,
    sql_types::{BigInt, Bool, Nullable, Text, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use im_protocol::protocol::{
    uk_update, uk_updates, P2pDevicePeer, UkUpdate, UkUpdates, UpdateP2pPeerExpiredCtor,
    UpdateShortCtor,
};
use tokio::sync::broadcast;
use uuid::Uuid;

use super::peer_certificate::postgres::{
    registered_certificate_is_active, PeerCertificateScope, PeerCertificateStoreError,
};
use crate::{envelope::rpc::PgPool, tenancy};

pub mod delivery;

/// Maximum events loaded per app in one poll.
pub const DELIVERY_BATCH_LIMIT: usize = 256;
const SCAN_BATCH_LIMIT: usize = 1000;
const SCAN_INTERVAL: Duration = Duration::from_secs(30);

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

/// Reads the app's retained expiry events inside the caller's tenant transaction.
pub fn read_recent_events(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    app_id: i64,
    after_id: i64,
) -> Result<Vec<P2pPeerRevocationEvent>, diesel::result::Error> {
    sql_query(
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
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<BigInt, _>(after_id)
    .bind::<BigInt, _>(DELIVERY_BATCH_LIMIT as i64)
    .load(conn)
}

/// Application, account and device key used to resume a peer scan.
pub type PeerCursor = (i64, i64, i64);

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

/// Result of checking one batch of registered certificates.
pub struct ProofScanPage {
    /// Registrations checked.
    pub checked: usize,
    /// Registrations invalidated and recorded for delivery.
    pub removed: usize,
    /// Resume position when the page was full.
    pub next: Option<PeerCursor>,
}

/// Checks and invalidates proofs atomically inside the caller's worker transaction.
pub fn scan_peer_proofs(
    conn: &mut PgConnection,
    host: Option<(Uuid, i64)>,
    after: Option<PeerCursor>,
    limit: usize,
    now: DateTime<Utc>,
) -> Result<ProofScanPage, PeerCertificateStoreError> {
    let peers = read_certified_peers(conn, host, after, limit)?;
    let next = peers
        .last()
        .filter(|_| peers.len() == limit)
        .map(|p| (p.app_id, p.account_id, p.device_id));
    let removed = invalidate_stale_proofs(conn, &peers, now)?;
    Ok(ProofScanPage {
        checked: peers.len(),
        removed,
        next,
    })
}

/// Locks one keyset page in the order used by peer registration before inspecting its proofs.
fn read_certified_peers(
    conn: &mut PgConnection,
    host: Option<(Uuid, i64)>,
    after: Option<PeerCursor>,
    limit: usize,
) -> Result<Vec<StoredPeer>, PeerCertificateStoreError> {
    let (tenant, host_app) = host.unzip();
    let first_app = host_app.unwrap_or(i64::MIN);
    let (app, account, device) = after.unwrap_or((first_app, i64::MIN, i64::MIN));
    Ok(sql_query(
        "SELECT p.tenant_id, p.app_id, p.account_id, p.device_id, c.certificate
         FROM ab_im.p2p_peers p
         INNER JOIN ab_im.p2p_call_certificates c
           ON (c.tenant_id, c.app_id, c.account_id, c.device_id) =
              (p.tenant_id, p.app_id, p.account_id, p.device_id)
         WHERE (p.app_id, p.account_id, p.device_id) > ($1,$2,$3)
           AND ($5 IS NULL OR p.tenant_id = $5)
           AND p.app_id BETWEEN COALESCE($6, '-9223372036854775808'::bigint)
                            AND COALESCE($6, 9223372036854775807)
         ORDER BY p.app_id, p.account_id, p.device_id
         LIMIT $4 FOR UPDATE OF p,c SKIP LOCKED",
    )
    .bind::<BigInt, _>(app)
    .bind::<BigInt, _>(account)
    .bind::<BigInt, _>(device)
    .bind::<BigInt, _>(limit as i64)
    .bind::<Nullable<SqlUuid>, _>(tenant)
    .bind::<Nullable<BigInt>, _>(host_app)
    .load(conn)?)
}

/// Records the invalidation only if the exact proof checked by the worker is still current.
fn invalidate_peer(
    conn: &mut PgConnection,
    peer: &StoredPeer,
) -> Result<bool, PeerCertificateStoreError> {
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
) -> Result<usize, PeerCertificateStoreError> {
    let mut removed = 0;
    for peer in peers {
        let scope = PeerCertificateScope {
            tenant: peer.tenant_id,
            app: peer.app_id,
            account: peer.account_id,
            device: peer.device_id,
        };
        let active = registered_certificate_is_active(conn, scope, &peer.certificate, now)?;
        if !active && invalidate_peer(conn, peer)? {
            removed += 1;
        }
    }
    Ok(removed)
}

#[derive(QueryableByName)]
struct PurgeResult {
    #[diesel(sql_type = BigInt)]
    pruned: i64,
    #[diesel(sql_type = BigInt)]
    removed: i64,
}

/// Removes revoked peers and expired events, then rechecks saved proofs for one host.
fn scan_host_page(
    pool: &PgPool,
    host: (Uuid, i64),
    after: Option<PeerCursor>,
) -> Result<(Option<PeerCursor>, bool), PeerCertificateStoreError> {
    let (tenant, app) = host;
    let mut conn = pool.get()?;
    tenancy::run_for_tenant(&mut conn, tenant, |conn| {
        tenancy::enter_im_worker_role(conn)?;
        let result = sql_query("SELECT * FROM mp_im.purge_revoked_p2p_peers_for_host($1,$2,$3)")
            .bind::<SqlUuid, _>(tenant)
            .bind::<BigInt, _>(app)
            .bind::<BigInt, _>(SCAN_BATCH_LIMIT as i64)
            .get_result::<PurgeResult>(conn)?;
        let remaining = SCAN_BATCH_LIMIT - result.removed as usize;
        let page = if remaining > 0 {
            scan_peer_proofs(conn, Some(host), after, remaining, Utc::now())?
        } else {
            ProofScanPage {
                checked: 0,
                removed: 0,
                next: after,
            }
        };
        let pending =
            page.next.is_some() || remaining == 0 || result.pruned == SCAN_BATCH_LIMIT as i64;
        tracing::debug!(
            app_id = app,
            checked = page.checked,
            removed = page.removed + result.removed as usize,
            pruned = result.pruned,
            "IM peer revocation page processed"
        );
        Ok((page.next, pending))
    })
}

/// Runs peer revocation scans only for hosts configured on this gateway.
///
/// Replicas skip rows locked by another worker. A subsequent scan revisits skipped rows.
pub async fn run_host_scans(
    pool: PgPool,
    hosts: BTreeMap<i64, Uuid>,
    mut shutdown: broadcast::Receiver<()>,
) {
    let mut interval = tokio::time::interval(SCAN_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = shutdown.recv() => break,
            _ = interval.tick() => {}
        }
        let mut pages: VecDeque<_> = hosts
            .iter()
            .map(|(&app, &tenant)| ((tenant, app), None))
            .collect();
        while let Some((host, after)) = pages.pop_front() {
            let pool = pool.clone();
            let page = tokio::task::spawn_blocking(move || scan_host_page(&pool, host, after));
            let result = tokio::select! {
                _ = shutdown.recv() => return,
                result = page => result,
            };
            match result {
                Ok(Ok((next, true))) => pages.push_back((host, next)),
                Ok(Ok((_, false))) => {}
                _ => tracing::warn!(app_id = host.1, "IM peer revocation scan unavailable"),
            }
        }
    }
}
