//! PostgreSQL adapter for P2P peer storage.

use std::sync::Arc;

use async_trait::async_trait;
use im_protocol::server::rpc::RpcServer;
use mp_kernel::clock::Clock;

use super::{
    validate_peer_record, P2pPeerError, P2pPeerRecord, P2pPeerResult, P2pPeerService, P2pPeerStore,
};

use crate::envelope::rpc::PgPool;
use crate::p2p::peer_certificate::postgres::PostgresPeerRegistrationAuthority;
use crate::p2p::rpc::p2p_peer_handlers::register_p2p_peer_handlers;
use crate::tenancy;
use diesel::sql_types::{BigInt, Bool, Text, Uuid as SqlUuid};
use diesel::PgConnection as DbConnection;
use diesel::{sql_query, QueryableByName, RunQueryDsl};

#[derive(Debug, thiserror::Error)]
enum PeerQueryError {
    #[error("app ID {0} has no tenant mapping")]
    UnboundApp(i64),
    #[error(transparent)]
    Database(#[from] diesel::result::Error),
}

/// Installs the peer registry RPCs with the same persistent store and proof policy as the platform host.
pub fn register_postgres_peer_handlers(
    rpc: &mut RpcServer,
    pool: PgPool,
    clock: Arc<dyn Clock>,
) -> P2pPeerResult<()> {
    let store = DieselP2pPeerStore::new(pool.clone())?;
    register_p2p_peer_handlers(
        |_, handler| rpc.register_handler(handler),
        Arc::new(P2pPeerService::new(store)),
        Some(Arc::new(PostgresPeerRegistrationAuthority::new(
            pool, clock,
        ))),
    );
    Ok(())
}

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

impl PeerRow {
    /// Decodes endpoint address metadata from a PostgreSQL registry row.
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

/// SQL-backed P2P peer registry store.
#[derive(Clone)]
pub struct DieselP2pPeerStore {
    pool: PgPool,
}

impl DieselP2pPeerStore {
    /// Connect a peer store to the migrated IM schema without running DDL.
    pub fn new(pool: PgPool) -> P2pPeerResult<Self> {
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
        let mut conn = self
            .pool
            .get()
            .map_err(|err| P2pPeerError::Storage(format!("peer pool: {err}")))?;
        tenancy::run_for_app(
            &mut conn,
            app_id,
            PeerQueryError::UnboundApp,
            |conn, tenant| query(conn, tenant).map_err(PeerQueryError::from),
        )
        .map_err(|err| P2pPeerError::Storage(format!("{operation}: {err}")))
    }

    /// Runs synchronous PostgreSQL work away from the network runtime.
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

/// Writes the current endpoint for a previously bound IM account and device.
fn execute_peer_upsert(
    conn: &mut DbConnection,
    peer: &P2pPeerRecord,
    direct_addrs_json: &str,
) -> Result<usize, diesel::result::Error> {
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

/// Lists the shared projection for peer reads.
fn select_columns_sql() -> &'static str {
    "app_id, account_id, device_id, endpoint_id, endpoint_ticket, relay_url, \
        direct_addrs_json, device_name, platform, updated_at, expires_at, web_relay_only"
}

/// Selects one active endpoint for this account and application.
fn select_peer_sql() -> String {
    return format!(
        "SELECT {} FROM ab_im.p2p_peers \
         WHERE app_id = $1 AND account_id = $2 AND device_id = $3 AND expires_at > $4 AND tenant_id = $5",
        select_columns_sql()
    );
}

/// Selects unexpired peers in a single tenant and application.
fn select_peers_sql() -> String {
    return format!(
        "SELECT {} FROM ab_im.p2p_peers \
         WHERE app_id = $1 AND ($2 = 0 OR account_id = $2) AND expires_at > $3 AND tenant_id = $4 \
         ORDER BY device_id ASC, endpoint_id ASC",
        select_columns_sql()
    );
}

/// Deletes only the endpoint that still matches the request.
fn delete_peer_sql() -> &'static str {
    {
        "DELETE FROM ab_im.p2p_peers \
            WHERE app_id = $1 AND account_id = $2 AND device_id = $3 AND endpoint_id = $4 AND tenant_id = $5"
    }
}
