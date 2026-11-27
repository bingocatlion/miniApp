use async_trait::async_trait;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

#[cfg(feature = "diesel-backend")]
use crate::db::{DbConnection, DbPool};
#[cfg(feature = "diesel-backend")]
use crate::repository::{diesel_impl::TenantTx, RepositoryError};
#[cfg(feature = "diesel-backend")]
use diesel::r2d2::{ConnectionManager, PooledConnection};
#[cfg(feature = "diesel-backend")]
use diesel::sql_types::{BigInt, Bool, Text, Uuid as SqlUuid};
#[cfg(feature = "diesel-backend")]
use diesel::{sql_query, QueryableByName, RunQueryDsl};

type PeerKey = (i64, i64, i64);
#[cfg(feature = "diesel-backend")]
type PooledConn = PooledConnection<ConnectionManager<DbConnection>>;

/// Backend record for a registered P2P device peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pPeerRecord {
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
    pub endpoint_id: String,
    pub endpoint_ticket: String,
    pub relay_url: String,
    pub direct_addrs: Vec<String>,
    pub device_name: String,
    pub platform: String,
    pub updated_at: i64,
    pub expires_at: i64,
    pub web_relay_only: bool,
}

/// Backend P2P peer result.
pub type P2pPeerResult<T> = Result<T, P2pPeerError>;

/// Backend P2P peer registry error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum P2pPeerError {
    #[error("invalid peer record: {0}")]
    InvalidPeer(String),
    #[error("peer storage error: {0}")]
    Storage(String),
}

fn validate_peer_record(peer: &P2pPeerRecord) -> P2pPeerResult<()> {
    if peer.app_id < 0 {
        return Err(P2pPeerError::InvalidPeer(
            "app_id must not be negative".to_string(),
        ));
    }
    if peer.account_id <= 0 {
        return Err(P2pPeerError::InvalidPeer(
            "account_id must be positive".to_string(),
        ));
    }
    if peer.device_id <= 0 {
        return Err(P2pPeerError::InvalidPeer(
            "device_id must be positive".to_string(),
        ));
    }
    if peer.endpoint_id.trim().is_empty() || peer.endpoint_ticket.trim().is_empty() {
        return Err(P2pPeerError::InvalidPeer(
            "endpoint id and ticket must not be empty".to_string(),
        ));
    }
    if peer.expires_at <= peer.updated_at {
        return Err(P2pPeerError::InvalidPeer(
            "expires_at must be greater than updated_at".to_string(),
        ));
    }
    Ok(())
}

/// Store boundary for Backend P2P peer registration and lookup.
#[async_trait]
pub trait P2pPeerStore: Clone + Send + Sync + 'static {
    async fn upsert_peer(&self, peer: P2pPeerRecord) -> P2pPeerResult<()>;

    /// Persists a peer and its verified platform certificate together in a durable store.
    async fn upsert_certified_peer(
        &self,
        peer: P2pPeerRecord,
        _certificate: String,
    ) -> P2pPeerResult<()> {
        self.upsert_peer(peer).await
    }

    async fn unregister_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: &str,
    ) -> P2pPeerResult<bool>;

    async fn get_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Option<P2pPeerRecord>>;

    async fn list_peers(
        &self,
        app_id: i64,
        account_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Vec<P2pPeerRecord>>;
}

/// Peer registry facade that keeps handlers independent of store choice.
#[derive(Clone)]
pub struct P2pPeerService<S>
where
    S: P2pPeerStore,
{
    store: S,
}

impl<S> P2pPeerService<S>
where
    S: P2pPeerStore,
{
    /// Create a peer registry service backed by a concrete store.
    pub fn new(store: S) -> Self {
        Self { store }
    }

    /// Register an online peer and normalize its expiration from ttl seconds.
    pub async fn register_peer(
        &self,
        peer: P2pPeerRecord,
        ttl_seconds: i64,
    ) -> P2pPeerResult<P2pPeerRecord> {
        self.register(peer, ttl_seconds, None).await
    }

    /// Registers a peer after the gateway authenticates its certificate and endpoint proof.
    pub async fn register_certified_peer(
        &self,
        peer: P2pPeerRecord,
        ttl_seconds: i64,
        certificate: String,
    ) -> P2pPeerResult<P2pPeerRecord> {
        self.register(peer, ttl_seconds, Some(certificate)).await
    }

    /// Normalizes discovery expiry and saves the required registration data.
    async fn register(
        &self,
        mut peer: P2pPeerRecord,
        ttl_seconds: i64,
        certificate: Option<String>,
    ) -> P2pPeerResult<P2pPeerRecord> {
        if ttl_seconds <= 0 {
            return Err(P2pPeerError::InvalidPeer(
                "ttl_seconds must be positive".to_string(),
            ));
        }
        let ttl_ms = ttl_seconds.checked_mul(1_000).ok_or_else(|| {
            P2pPeerError::InvalidPeer("ttl_seconds overflowed milliseconds".to_string())
        })?;
        peer.expires_at = peer.updated_at.checked_add(ttl_ms).ok_or_else(|| {
            P2pPeerError::InvalidPeer("peer expiration timestamp overflowed".to_string())
        })?;
        match certificate {
            Some(certificate) => {
                self.store
                    .upsert_certified_peer(peer.clone(), certificate)
                    .await?;
            }
            None => self.store.upsert_peer(peer.clone()).await?,
        }
        Ok(peer)
    }

    /// Unregister the peer only when the endpoint id matches the current record.
    pub async fn unregister_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: &str,
    ) -> P2pPeerResult<bool> {
        self.store
            .unregister_peer(app_id, account_id, device_id, endpoint_id)
            .await
    }

    /// Return one non-expired online peer.
    pub async fn get_online_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Option<P2pPeerRecord>> {
        self.store
            .get_peer(app_id, account_id, device_id, now_ms)
            .await
    }

    /// Returns online peers in one app, optionally filtered by a nonzero account ID.
    pub async fn list_online_peers(
        &self,
        app_id: i64,
        account_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Vec<P2pPeerRecord>> {
        self.store.list_peers(app_id, account_id, now_ms).await
    }
}

/// In-memory P2P peer registry for tests and single-process development.
#[derive(Clone, Default)]
pub struct MemoryP2pPeerStore {
    peers: Arc<Mutex<HashMap<PeerKey, P2pPeerRecord>>>,
}

impl MemoryP2pPeerStore {
    fn key(peer: &P2pPeerRecord) -> PeerKey {
        (peer.app_id, peer.account_id, peer.device_id)
    }
}

#[async_trait]
impl P2pPeerStore for MemoryP2pPeerStore {
    async fn upsert_peer(&self, peer: P2pPeerRecord) -> P2pPeerResult<()> {
        validate_peer_record(&peer)?;
        self.peers.lock().insert(Self::key(&peer), peer);
        Ok(())
    }

    async fn unregister_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: &str,
    ) -> P2pPeerResult<bool> {
        let key = (app_id, account_id, device_id);
        let mut peers = self.peers.lock();
        let Some(peer) = peers.get(&key) else {
            return Ok(false);
        };
        if peer.endpoint_id != endpoint_id {
            return Ok(false);
        }
        peers.remove(&key);
        Ok(true)
    }

    async fn get_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Option<P2pPeerRecord>> {
        Ok(self
            .peers
            .lock()
            .get(&(app_id, account_id, device_id))
            .filter(|peer| peer.expires_at > now_ms)
            .cloned())
    }

    async fn list_peers(
        &self,
        app_id: i64,
        account_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Vec<P2pPeerRecord>> {
        let mut peers: Vec<P2pPeerRecord> = self
            .peers
            .lock()
            .values()
            .filter(|peer| {
                peer.app_id == app_id
                    && (account_id == 0 || peer.account_id == account_id)
                    && peer.expires_at > now_ms
            })
            .cloned()
            .collect();
        peers.sort_by(|left, right| {
            left.device_id
                .cmp(&right.device_id)
                .then_with(|| left.endpoint_id.cmp(&right.endpoint_id))
        });
        Ok(peers)
    }
}

#[cfg(feature = "diesel-backend")]
#[derive(Debug, QueryableByName)]
struct PeerRow {
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    account_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = Text)]
    endpoint_id: String,
    #[diesel(sql_type = Text)]
    endpoint_ticket: String,
    #[diesel(sql_type = Text)]
    relay_url: String,
    #[diesel(sql_type = Text)]
    direct_addrs_json: String,
    #[diesel(sql_type = Text)]
    device_name: String,
    #[diesel(sql_type = Text)]
    platform: String,
    #[diesel(sql_type = BigInt)]
    updated_at: i64,
    #[diesel(sql_type = BigInt)]
    expires_at: i64,
    #[diesel(sql_type = Bool)]
    web_relay_only: bool,
}

#[cfg(feature = "diesel-backend")]
impl PeerRow {
    fn into_record(self) -> P2pPeerResult<P2pPeerRecord> {
        let direct_addrs = serde_json::from_str::<Vec<String>>(&self.direct_addrs_json)
            .map_err(|err| P2pPeerError::Storage(format!("decode peer direct_addrs: {err}")))?;
        Ok(P2pPeerRecord {
            app_id: self.app_id,
            account_id: self.account_id,
            device_id: self.device_id,
            endpoint_id: self.endpoint_id,
            endpoint_ticket: self.endpoint_ticket,
            relay_url: self.relay_url,
            direct_addrs,
            device_name: self.device_name,
            platform: self.platform,
            updated_at: self.updated_at,
            expires_at: self.expires_at,
            web_relay_only: self.web_relay_only,
        })
    }
}

#[cfg(feature = "diesel-backend")]
/// SQL-backed P2P peer registry store.
#[derive(Clone)]
pub struct DieselP2pPeerStore {
    pool: DbPool,
}

#[cfg(feature = "diesel-backend")]
impl DieselP2pPeerStore {
    /// Connect a peer store to the migrated IM schema without running DDL.
    pub fn new(pool: DbPool) -> P2pPeerResult<Self> {
        let mut conn = pool
            .get()
            .map_err(|err| P2pPeerError::Storage(format!("peer pool: {err}")))?;
        sql_query("SELECT 1 FROM ab_im.p2p_peers LIMIT 0")
            .execute(&mut conn)
            .map_err(|err| P2pPeerError::Storage(format!("check peer migration: {err}")))?;
        Ok(Self { pool })
    }

    /// Runs an app-scoped peer query under the IM tenant policy.
    fn run_for_app<T>(
        &self,
        app_id: i64,
        operation: &'static str,
        query: impl FnOnce(&mut DbConnection, uuid::Uuid) -> Result<T, diesel::result::Error>,
    ) -> P2pPeerResult<T> {
        let mut conn = self.connection()?;
        TenantTx::run_for_app(&mut conn, app_id, |conn, tenant_id| {
            query(conn, tenant_id).map_err(RepositoryError::from)
        })
        .map_err(|err| P2pPeerError::Storage(format!("{operation}: {err}")))
    }

    fn connection(&self) -> P2pPeerResult<PooledConn> {
        let mut conn = self
            .pool
            .get()
            .map_err(|err| P2pPeerError::Storage(format!("peer pool: {err}")))?;
        let _ = &mut conn;
        Ok(conn)
    }

    async fn run_blocking<T, F>(&self, op: &'static str, f: F) -> P2pPeerResult<T>
    where
        T: Send + 'static,
        F: FnOnce(Self) -> P2pPeerResult<T> + Send + 'static,
    {
        let store = self.clone();
        tokio::task::spawn_blocking(move || f(store))
            .await
            .map_err(|err| P2pPeerError::Storage(format!("{op} join failed: {err}")))?
    }

    /// Saves the endpoint and certificate within one scoped transaction.
    async fn save_peer(
        &self,
        peer: P2pPeerRecord,
        certificate: Option<String>,
    ) -> P2pPeerResult<()> {
        validate_peer_record(&peer)?;
        self.run_blocking("upsert p2p peer", move |store| {
            let direct_addrs_json = serde_json::to_string(&peer.direct_addrs)
                .map_err(|err| P2pPeerError::Storage(format!("encode peer direct_addrs: {err}")))?;
            store.run_for_app(peer.app_id, "upsert p2p peer", |conn, tenant| {
                execute_peer_upsert(conn, &peer, &direct_addrs_json)?;
                if let Some(certificate) = certificate {
                    sql_query(
                        "INSERT INTO ab_im.p2p_call_certificates
                         (tenant_id, app_id, account_id, device_id, certificate)
                         VALUES ($1,$2,$3,$4,$5)
                         ON CONFLICT (app_id, account_id, device_id) DO UPDATE
                         SET certificate = EXCLUDED.certificate",
                    )
                    .bind::<SqlUuid, _>(tenant)
                    .bind::<BigInt, _>(peer.app_id)
                    .bind::<BigInt, _>(peer.account_id)
                    .bind::<BigInt, _>(peer.device_id)
                    .bind::<Text, _>(certificate)
                    .execute(conn)?;
                }
                Ok(())
            })
        })
        .await
    }
}

#[cfg(feature = "diesel-backend")]
#[async_trait]
impl P2pPeerStore for DieselP2pPeerStore {
    async fn upsert_peer(&self, peer: P2pPeerRecord) -> P2pPeerResult<()> {
        self.save_peer(peer, None).await
    }

    /// Persists both records before reporting registration success.
    async fn upsert_certified_peer(
        &self,
        peer: P2pPeerRecord,
        certificate: String,
    ) -> P2pPeerResult<()> {
        self.save_peer(peer, Some(certificate)).await
    }

    async fn unregister_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        endpoint_id: &str,
    ) -> P2pPeerResult<bool> {
        let endpoint_id = endpoint_id.to_string();
        self.run_blocking("unregister p2p peer", move |store| {
            store.run_for_app(app_id, "unregister p2p peer", |conn, tenant_id| {
                sql_query(delete_peer_sql())
                    .bind::<BigInt, _>(app_id)
                    .bind::<BigInt, _>(account_id)
                    .bind::<BigInt, _>(device_id)
                    .bind::<Text, _>(&endpoint_id)
                    .bind::<SqlUuid, _>(tenant_id)
                    .execute(conn)
                    .map(|removed| removed > 0)
            })
        })
        .await
    }

    async fn get_peer(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Option<P2pPeerRecord>> {
        self.run_blocking("get p2p peer", move |store| {
            let rows = store.run_for_app(app_id, "get p2p peer", |conn, tenant_id| {
                sql_query(select_peer_sql())
                    .bind::<BigInt, _>(app_id)
                    .bind::<BigInt, _>(account_id)
                    .bind::<BigInt, _>(device_id)
                    .bind::<BigInt, _>(now_ms)
                    .bind::<SqlUuid, _>(tenant_id)
                    .load::<PeerRow>(conn)
            })?;
            let Some(row) = rows.into_iter().next() else {
                return Ok(None);
            };
            row.into_record().map(Some)
        })
        .await
    }

    async fn list_peers(
        &self,
        app_id: i64,
        account_id: i64,
        now_ms: i64,
    ) -> P2pPeerResult<Vec<P2pPeerRecord>> {
        self.run_blocking("list p2p peers", move |store| {
            store
                .run_for_app(app_id, "list p2p peers", |conn, tenant_id| {
                    sql_query(select_peers_sql())
                        .bind::<BigInt, _>(app_id)
                        .bind::<BigInt, _>(account_id)
                        .bind::<BigInt, _>(now_ms)
                        .bind::<SqlUuid, _>(tenant_id)
                        .load::<PeerRow>(conn)
                })?
                .into_iter()
                .map(PeerRow::into_record)
                .collect()
        })
        .await
    }
}

#[cfg(feature = "diesel-backend")]
fn execute_peer_upsert(
    conn: &mut DbConnection,
    peer: &P2pPeerRecord,
    direct_addrs_json: &str,
) -> Result<usize, diesel::result::Error> {
    #[cfg(feature = "diesel-backend")]
    {
        sql_query(
            "INSERT INTO ab_im.p2p_peers (\
                app_id, account_id, device_id, endpoint_id, endpoint_ticket,\
                relay_url, direct_addrs_json, device_name, platform, updated_at,\
                expires_at, web_relay_only\
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)\
            ON CONFLICT (app_id, account_id, device_id) DO UPDATE SET \
                endpoint_id = EXCLUDED.endpoint_id,\
                endpoint_ticket = EXCLUDED.endpoint_ticket,\
                relay_url = EXCLUDED.relay_url,\
                direct_addrs_json = EXCLUDED.direct_addrs_json,\
                device_name = EXCLUDED.device_name,\
                platform = EXCLUDED.platform,\
                updated_at = EXCLUDED.updated_at,\
                expires_at = EXCLUDED.expires_at,\
                web_relay_only = EXCLUDED.web_relay_only",
        )
        .bind::<BigInt, _>(peer.app_id)
        .bind::<BigInt, _>(peer.account_id)
        .bind::<BigInt, _>(peer.device_id)
        .bind::<Text, _>(&peer.endpoint_id)
        .bind::<Text, _>(&peer.endpoint_ticket)
        .bind::<Text, _>(&peer.relay_url)
        .bind::<Text, _>(direct_addrs_json)
        .bind::<Text, _>(&peer.device_name)
        .bind::<Text, _>(&peer.platform)
        .bind::<BigInt, _>(peer.updated_at)
        .bind::<BigInt, _>(peer.expires_at)
        .bind::<Bool, _>(peer.web_relay_only)
        .execute(conn)
    }
}

#[cfg(feature = "diesel-backend")]
fn select_columns_sql() -> &'static str {
    "app_id, account_id, device_id, endpoint_id, endpoint_ticket, relay_url, \
        direct_addrs_json, device_name, platform, updated_at, expires_at, web_relay_only"
}

#[cfg(feature = "diesel-backend")]
fn select_peer_sql() -> String {
    #[cfg(feature = "diesel-backend")]
    return format!(
        "SELECT {} FROM ab_im.p2p_peers \
         WHERE app_id = $1 AND account_id = $2 AND device_id = $3 AND expires_at > $4 AND tenant_id = $5",
        select_columns_sql()
    );
}

#[cfg(feature = "diesel-backend")]
fn select_peers_sql() -> String {
    #[cfg(feature = "diesel-backend")]
    return format!(
        "SELECT {} FROM ab_im.p2p_peers \
         WHERE app_id = $1 AND ($2 = 0 OR account_id = $2) AND expires_at > $3 AND tenant_id = $4 \
         ORDER BY device_id ASC, endpoint_id ASC",
        select_columns_sql()
    );
}

#[cfg(feature = "diesel-backend")]
fn delete_peer_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        "DELETE FROM ab_im.p2p_peers \
            WHERE app_id = $1 AND account_id = $2 AND device_id = $3 AND endpoint_id = $4 AND tenant_id = $5"
    }
}
