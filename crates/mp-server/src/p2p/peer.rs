use async_trait::async_trait;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

#[cfg(feature = "diesel-backend")]
use crate::db::{DbConnection, DbPool};
#[cfg(feature = "diesel-backend")]
use diesel::connection::SimpleConnection;
#[cfg(feature = "diesel-backend")]
use diesel::r2d2::{ConnectionManager, PooledConnection};
#[cfg(feature = "diesel-backend")]
use diesel::sql_types::{BigInt, Bool, Text};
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
        mut peer: P2pPeerRecord,
        ttl_seconds: i64,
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
        self.store.upsert_peer(peer.clone()).await?;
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

    /// Return non-expired online peers for one app/account scope.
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
                peer.app_id == app_id && peer.account_id == account_id && peer.expires_at > now_ms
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
/// Canonical SQL DDL for the `p2p_peers` table.
pub const P2P_PEERS_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS p2p_peers (
    app_id BIGINT NOT NULL,
    account_id BIGINT NOT NULL,
    device_id BIGINT NOT NULL,
    endpoint_id VARCHAR(128) NOT NULL,
    endpoint_ticket TEXT NOT NULL,
    relay_url TEXT NOT NULL,
    direct_addrs_json TEXT NOT NULL DEFAULT '[]',
    device_name VARCHAR(255) NOT NULL,
    platform VARCHAR(64) NOT NULL,
    updated_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    web_relay_only BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (app_id, account_id, device_id)
);
CREATE INDEX IF NOT EXISTS idx_p2p_peers_account
    ON p2p_peers(app_id, account_id, expires_at);
CREATE INDEX IF NOT EXISTS idx_p2p_peers_endpoint
    ON p2p_peers(app_id, account_id, device_id, endpoint_id);
"#;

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
    /// Create a Diesel peer registry store and ensure the peer table exists.
    pub fn new(pool: DbPool) -> P2pPeerResult<Self> {
        let store = Self { pool };
        store.ensure_schema()?;
        Ok(store)
    }

    fn ensure_schema(&self) -> P2pPeerResult<()> {
        let mut conn = self.connection()?;
        {
            for ddl in [
                create_peer_table_sql(),
                create_peer_account_index_sql(),
                create_peer_endpoint_index_sql(),
            ] {
                conn.batch_execute(ddl).map_err(|err| {
                    P2pPeerError::Storage(format!("ensure p2p peer schema: {err}"))
                })?;
            }
            Ok(())
        }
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
}

#[cfg(feature = "diesel-backend")]
#[async_trait]
impl P2pPeerStore for DieselP2pPeerStore {
    async fn upsert_peer(&self, peer: P2pPeerRecord) -> P2pPeerResult<()> {
        validate_peer_record(&peer)?;
        self.run_blocking("upsert p2p peer", move |store| {
            let direct_addrs_json = serde_json::to_string(&peer.direct_addrs)
                .map_err(|err| P2pPeerError::Storage(format!("encode peer direct_addrs: {err}")))?;
            let mut conn = store.connection()?;
            execute_peer_upsert(&mut conn, &peer, &direct_addrs_json)
                .map(|_| ())
                .map_err(|err| P2pPeerError::Storage(format!("upsert p2p peer: {err}")))
        })
        .await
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
            let mut conn = store.connection()?;
            sql_query(delete_peer_sql())
                .bind::<BigInt, _>(app_id)
                .bind::<BigInt, _>(account_id)
                .bind::<BigInt, _>(device_id)
                .bind::<Text, _>(&endpoint_id)
                .execute(&mut conn)
                .map(|removed| removed > 0)
                .map_err(|err| P2pPeerError::Storage(format!("unregister p2p peer: {err}")))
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
            let mut conn = store.connection()?;
            let rows = sql_query(select_peer_sql())
                .bind::<BigInt, _>(app_id)
                .bind::<BigInt, _>(account_id)
                .bind::<BigInt, _>(device_id)
                .bind::<BigInt, _>(now_ms)
                .load::<PeerRow>(&mut conn)
                .map_err(|err| P2pPeerError::Storage(format!("get p2p peer: {err}")))?;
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
            let mut conn = store.connection()?;
            sql_query(select_peers_sql())
                .bind::<BigInt, _>(app_id)
                .bind::<BigInt, _>(account_id)
                .bind::<BigInt, _>(now_ms)
                .load::<PeerRow>(&mut conn)
                .map_err(|err| P2pPeerError::Storage(format!("list p2p peers: {err}")))?
                .into_iter()
                .map(PeerRow::into_record)
                .collect()
        })
        .await
    }
}

#[cfg(feature = "diesel-backend")]
fn create_peer_table_sql() -> &'static str {
    {
        return "CREATE TABLE IF NOT EXISTS p2p_peers (\
            app_id BIGINT NOT NULL,\
            account_id BIGINT NOT NULL,\
            device_id BIGINT NOT NULL,\
            endpoint_id VARCHAR(128) NOT NULL,\
            endpoint_ticket TEXT NOT NULL,\
            relay_url TEXT NOT NULL,\
            direct_addrs_json TEXT NOT NULL DEFAULT '[]',\
            device_name VARCHAR(255) NOT NULL,\
            platform VARCHAR(64) NOT NULL,\
            updated_at BIGINT NOT NULL,\
            expires_at BIGINT NOT NULL,\
            web_relay_only BOOLEAN NOT NULL DEFAULT FALSE,\
            PRIMARY KEY (app_id, account_id, device_id)\
        )";
    }
}

#[cfg(feature = "diesel-backend")]
fn create_peer_account_index_sql() -> &'static str {
    {
        return "CREATE INDEX IF NOT EXISTS idx_p2p_peers_account \
            ON p2p_peers(app_id, account_id, expires_at)";
    }
}

#[cfg(feature = "diesel-backend")]
fn create_peer_endpoint_index_sql() -> &'static str {
    {
        return "CREATE INDEX IF NOT EXISTS idx_p2p_peers_endpoint \
            ON p2p_peers(app_id, account_id, device_id, endpoint_id)";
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
        return sql_query(
            "INSERT INTO p2p_peers (\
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
        .execute(conn);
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
        "SELECT {} FROM p2p_peers \
         WHERE app_id = $1 AND account_id = $2 AND device_id = $3 AND expires_at > $4",
        select_columns_sql()
    );
}

#[cfg(feature = "diesel-backend")]
fn select_peers_sql() -> String {
    #[cfg(feature = "diesel-backend")]
    return format!(
        "SELECT {} FROM p2p_peers \
         WHERE app_id = $1 AND account_id = $2 AND expires_at > $3 \
         ORDER BY device_id ASC, endpoint_id ASC",
        select_columns_sql()
    );
}

#[cfg(feature = "diesel-backend")]
fn delete_peer_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "DELETE FROM p2p_peers \
            WHERE app_id = $1 AND account_id = $2 AND device_id = $3 AND endpoint_id = $4";
    }
}
