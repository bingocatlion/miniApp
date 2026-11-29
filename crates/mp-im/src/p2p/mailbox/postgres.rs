//! Diesel-backed P2P mailbox storage.
//!
//! The mailbox stores only encrypted envelopes. Backend persistence is scoped by
//! `(app_id, target_account_id, target_device_id, item_id)` so one account with
//! multiple devices can keep independent offline queues.

use super::quota::P2pMailboxQuotaPolicy;
use super::traits::{P2pMailboxError, P2pMailboxResult, P2pMailboxStore};
use super::{P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxState};
use async_trait::async_trait;
use diesel::connection::Connection;
use diesel::r2d2::{ConnectionManager, PooledConnection};
use diesel::sql_types::{Array, BigInt, Bool, Integer, Nullable, Text, Uuid as SqlUuid};
use diesel::{sql_query, PgConnection as DbConnection, QueryableByName, RunQueryDsl};
use std::collections::{BTreeSet, HashSet};
use std::{sync::Arc, time::Duration};
use tokio::{sync::broadcast, time::MissedTickBehavior};
use uuid::Uuid;

use crate::envelope::rpc::PgPool;
use crate::p2p::peer_certificate::postgres::{
    read_registered_certificate, registered_certificate_is_active, PeerCertificateScope,
};
use crate::tenancy;
use mp_kernel::clock::{Clock, SystemClock};

type PooledConn = PooledConnection<ConnectionManager<DbConnection>>;

type PayloadSqlType = diesel::sql_types::Bytea;
const EXPIRY_BATCH_LIMIT: usize = 1000;
const EXPIRY_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, QueryableByName)]
struct MailboxItemRow {
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = Text)]
    item_id: String,
    #[diesel(sql_type = BigInt)]
    sender_account_id: i64,
    #[diesel(sql_type = BigInt)]
    sender_device_id: i64,
    #[diesel(sql_type = BigInt)]
    target_account_id: i64,
    #[diesel(sql_type = BigInt)]
    target_device_id: i64,
    #[diesel(sql_type = Integer)]
    payload_type: i32,
    #[diesel(sql_type = PayloadSqlType)]
    encrypted_payload: Vec<u8>,
    #[diesel(sql_type = Text)]
    encrypted_file_refs: String,
    #[diesel(sql_type = BigInt)]
    size_bytes: i64,
    #[diesel(sql_type = Integer)]
    route: i32,
    #[diesel(sql_type = Integer)]
    delivery_state: i32,
    #[diesel(sql_type = Text)]
    trace_id: String,
    #[diesel(sql_type = BigInt)]
    created_at: i64,
    #[diesel(sql_type = BigInt)]
    expires_at: i64,
}

#[derive(Debug, QueryableByName)]
struct CountSizeRow {
    #[diesel(sql_type = BigInt)]
    item_count: i64,
    #[diesel(sql_type = BigInt)]
    total_size_bytes: i64,
}

#[derive(Debug, QueryableByName)]
struct ItemIdRow {
    #[diesel(sql_type = Text)]
    item_id: String,
}

#[derive(QueryableByName)]
struct DeviceUsage {
    #[diesel(sql_type = BigInt)]
    bytes: i64,
}

#[derive(QueryableByName)]
struct SenderAuthority {
    #[diesel(sql_type = Bool)]
    allowed: bool,
}

/// SQL-backed P2P mailbox store.
#[derive(Clone)]
pub struct DieselP2pMailboxStore {
    pool: PgPool,
    clock: Arc<dyn Clock>,
}

impl DieselP2pMailboxStore {
    /// Connect a mailbox store to the migrated IM schema without running DDL.
    pub fn new(pool: PgPool) -> P2pMailboxResult<Self> {
        let store = Self {
            pool,
            clock: Arc::new(SystemClock),
        };
        sql_query("SELECT 1 FROM ab_im.p2p_mailbox_items LIMIT 0")
            .execute(&mut store.connection()?)
            .map_err(|err| P2pMailboxError::Storage(format!("check mailbox migration: {err}")))?;
        Ok(store)
    }

    /// Checks platform sender certificates using the supplied authority clock.
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Sweeps expired items for each configured host at startup and every minute.
    pub async fn run_expiry_until_shutdown(
        &self,
        hosts: BTreeSet<(Uuid, i64)>,
        mut shutdown: broadcast::Receiver<()>,
    ) {
        let hosts = Arc::new(hosts);
        let mut ticker = tokio::time::interval(EXPIRY_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = shutdown.recv() => break,
                _ = ticker.tick() => {
                    if let Err(error) = self.sweep_hosts(Arc::clone(&hosts)).await {
                        tracing::warn!(%error, "IM mailbox expiry sweep unavailable");
                    }
                }
            }
        }
    }

    /// Processes one bounded batch per host using the regular IM gateway database role.
    async fn sweep_hosts(&self, hosts: Arc<BTreeSet<(Uuid, i64)>>) -> P2pMailboxResult<()> {
        self.run_blocking("p2p mailbox expiry sweep", move |store| {
            let mut connection = store.connection()?;
            let cutoff = store.clock.now().timestamp_millis();
            for &(tenant, app) in hosts.iter() {
                let result = tenancy::run_for_tenant(&mut connection, tenant, |conn| {
                    expire_mailbox_batch(conn, cutoff, EXPIRY_BATCH_LIMIT, Some((tenant, app)))
                });
                match result {
                    Ok(deleted) => {
                        tracing::debug!(app_id = app, deleted, "IM mailbox expiry batch")
                    }
                    Err(error) => {
                        tracing::warn!(app_id = app, %error, "IM mailbox expiry batch unavailable")
                    }
                }
            }
            Ok(())
        })
        .await
    }

    /// Borrows one PostgreSQL connection from the mailbox pool.
    fn connection(&self) -> P2pMailboxResult<PooledConn> {
        self.pool
            .get()
            .map_err(|err| P2pMailboxError::Storage(format!("mailbox pool: {err}")))
    }

    async fn run_blocking<T, F>(&self, op: &'static str, f: F) -> P2pMailboxResult<T>
    where
        T: Send + 'static,
        F: FnOnce(Self) -> P2pMailboxResult<T> + Send + 'static,
    {
        let store = self.clone();
        tokio::task::spawn_blocking(move || f(store))
            .await
            .map_err(|err| P2pMailboxError::Storage(format!("{op} join failed: {err}")))?
    }

    /// Runs an app-scoped mailbox query under the IM tenant policy.
    fn run_for_app<T>(
        &self,
        app_id: i64,
        operation: &'static str,
        query: impl FnOnce(&mut DbConnection, Uuid) -> Result<T, diesel::result::Error>,
    ) -> P2pMailboxResult<T> {
        let mut conn = self.connection()?;
        tenancy::run_for_app(
            &mut conn,
            app_id,
            |_| P2pMailboxError::Storage("mailbox app is not bound to a tenant".into()),
            |conn, tenant_id| query(conn, tenant_id).map_err(P2pMailboxError::from),
        )
        .map_err(|err| P2pMailboxError::Storage(format!("{operation}: {err}")))
    }

    fn validate_item(item: &P2pMailboxItem) -> P2pMailboxResult<()> {
        if item.item_id.trim().is_empty() {
            return Err(P2pMailboxError::InvalidItem(
                "item_id must not be empty".to_string(),
            ));
        }
        if item.expires_at <= item.created_at {
            return Err(P2pMailboxError::InvalidItem(
                "expires_at must be greater than created_at".to_string(),
            ));
        }
        if item.size_bytes > i64::MAX as u64 {
            return Err(P2pMailboxError::InvalidItem(
                "size_bytes exceeds i64 storage limit".to_string(),
            ));
        }
        Ok(())
    }

    /// Validates and sorts items ahead of the write transaction and its account locks.
    fn prepare_batch(items: &mut [P2pMailboxItem]) -> P2pMailboxResult<P2pMailboxQuotaPolicy> {
        let policy = P2pMailboxQuotaPolicy::default();
        for item in items.iter() {
            Self::validate_item(item)?;
            policy.check_item(item)?;
        }
        items.sort_by_key(|item| (item.app_id, item.target_account_id));
        Ok(policy)
    }
}

/// Deletes a bounded batch of due rows from the tenant transaction or a fenced worker transaction.
pub fn expire_mailbox_batch(
    conn: &mut DbConnection,
    cutoff: i64,
    limit: usize,
    host: Option<(Uuid, i64)>,
) -> Result<usize, diesel::result::Error> {
    sql_query(
        "WITH expired AS (
             SELECT tenant_id, app_id, target_account_id, target_device_id, item_id
             FROM ab_im.p2p_mailbox_items
             WHERE expires_at <= $1 AND ($3 IS NULL OR (tenant_id = $3 AND app_id = $4))
             ORDER BY expires_at, app_id, target_account_id, target_device_id, item_id
             LIMIT $2 FOR UPDATE SKIP LOCKED
         )
         DELETE FROM ab_im.p2p_mailbox_items AS mailbox USING expired
         WHERE (mailbox.tenant_id, mailbox.app_id, mailbox.target_account_id,
                mailbox.target_device_id, mailbox.item_id) =
               (expired.tenant_id, expired.app_id, expired.target_account_id,
                expired.target_device_id, expired.item_id)",
    )
    .bind::<BigInt, _>(cutoff)
    .bind::<BigInt, _>(i64::try_from(limit).unwrap_or(i64::MAX))
    .bind::<Nullable<SqlUuid>, _>(host.map(|(tenant, _)| tenant))
    .bind::<Nullable<BigInt>, _>(host.map(|(_, app)| app))
    .execute(conn)
}

/// Enqueues server-generated notices inside the caller's already scoped transaction.
pub fn write_terminal_batch(
    conn: &mut DbConnection,
    tenant: Uuid,
    app_id: i64,
    items: &mut [P2pMailboxItem],
) -> P2pMailboxResult<()> {
    let policy = DieselP2pMailboxStore::prepare_batch(items)?;
    let Some(sender) = items
        .first()
        .map(|item| (item.sender_account_id, item.sender_device_id))
    else {
        return Ok(());
    };
    if items.iter().any(|item| {
        item.app_id != app_id || (item.sender_account_id, item.sender_device_id) != sender
    }) {
        return Err(P2pMailboxError::SenderDenied);
    }
    authorize_platform_sender(conn, tenant, app_id, sender.0, sender.1, &SystemClock)?;
    for group in items.chunk_by(|left, right| left.target_account_id == right.target_account_id) {
        write_account_batch(
            conn,
            tenant,
            app_id,
            group[0].target_account_id,
            group,
            policy,
        )?;
    }
    Ok(())
}

#[async_trait]
impl P2pMailboxStore for DieselP2pMailboxStore {
    /// Checks committed usage under an account lock and rolls back the whole batch on overage.
    async fn put_batch(&self, mut items: Vec<P2pMailboxItem>) -> P2pMailboxResult<()> {
        let policy = Self::prepare_batch(&mut items)?;
        self.run_blocking("p2p mailbox put_batch", move |store| {
            let mut conn = store.connection()?;
            conn.build_transaction().read_committed().run(|conn| {
                for group in items.chunk_by(|left, right| {
                    (left.app_id, left.target_account_id) == (right.app_id, right.target_account_id)
                }) {
                    let (app_id, account_id) = (group[0].app_id, group[0].target_account_id);
                    let tenant = tenancy::resolve_app_tenant(conn, app_id)
                        .map_err(|error| P2pMailboxError::Storage(error.to_string()))?
                        .ok_or_else(|| {
                            P2pMailboxError::Storage("mailbox app is not bound to a tenant".into())
                        })?;
                    tenancy::run_for_tenant(conn, tenant, |conn| {
                        write_account_batch(conn, tenant, app_id, account_id, group, policy)
                    })?;
                }
                Ok(())
            })
        })
        .await
    }

    /// Locks the current device binding before any platform mailbox write in the same transaction.
    async fn put_platform_batch(
        &self,
        tenant_id: Uuid,
        mut items: Vec<P2pMailboxItem>,
    ) -> P2pMailboxResult<()> {
        let policy = Self::prepare_batch(&mut items)?;
        let Some(first) = items.first() else {
            return Ok(());
        };
        let (app_id, account_id, device_id) = (
            first.app_id,
            first.sender_account_id,
            first.sender_device_id,
        );
        if items.iter().any(|item| {
            (item.app_id, item.sender_account_id, item.sender_device_id)
                != (app_id, account_id, device_id)
        }) {
            return Err(P2pMailboxError::SenderDenied);
        }
        self.run_blocking("p2p platform mailbox put_batch", move |store| {
            let mut conn = store.connection()?;
            conn.build_transaction().read_committed().run(|conn| {
                tenancy::run_for_tenant(conn, tenant_id, |conn| {
                    authorize_platform_sender(
                        conn,
                        tenant_id,
                        app_id,
                        account_id,
                        device_id,
                        store.clock.as_ref(),
                    )?;
                    for group in items
                        .chunk_by(|left, right| left.target_account_id == right.target_account_id)
                    {
                        write_account_batch(
                            conn,
                            tenant_id,
                            app_id,
                            group[0].target_account_id,
                            group,
                            policy,
                        )?;
                    }
                    Ok(())
                })
            })
        })
        .await
    }

    async fn get_state(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
    ) -> P2pMailboxResult<P2pMailboxState> {
        let (item_count, total_size_bytes) = self
            .count_size(app_id, target_account_id, Some(target_device_id))
            .await?;
        Ok(P2pMailboxState {
            app_id,
            target_account_id,
            target_device_id,
            item_count,
            total_size_bytes,
        })
    }

    async fn pull(&self, query: P2pMailboxPullQuery) -> P2pMailboxResult<Vec<P2pMailboxItem>> {
        self.run_blocking("p2p mailbox pull", move |store| {
            store.run_for_app(query.app_id, "pull", |conn, tenant_id| {
                select_pull_sql(query.limit)
                    .bind::<BigInt, _>(query.app_id)
                    .bind::<BigInt, _>(query.target_account_id)
                    .bind::<BigInt, _>(query.target_device_id)
                    .bind::<BigInt, _>(query.now_ms)
                    .bind::<SqlUuid, _>(tenant_id)
                    .bind::<Bool, _>(query.include_call_state)
                    .bind::<Integer, _>(
                        im_protocol::protocol::P2pPayloadTypeValue::P2pPayloadCallState as i32,
                    )
                    .load::<MailboxItemRow>(conn)
                    .map(|rows| rows.into_iter().map(row_to_item).collect())
            })
        })
        .await
    }

    /// Reports only the rows deleted by this transaction, even when a retry is concurrent.
    async fn ack_delete_items(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<Vec<String>> {
        self.run_blocking("p2p mailbox ack_delete", move |store| {
            store.run_for_app(app_id, "ack_delete", |conn, tenant_id| {
                let rows = sql_query(delete_item_sql())
                    .bind::<BigInt, _>(app_id)
                    .bind::<BigInt, _>(target_account_id)
                    .bind::<BigInt, _>(target_device_id)
                    .bind::<Array<Text>, _>(&item_ids)
                    .bind::<SqlUuid, _>(tenant_id)
                    .load::<ItemIdRow>(conn)?;
                let mut deleted: HashSet<_> = rows.into_iter().map(|row| row.item_id).collect();
                Ok(item_ids
                    .into_iter()
                    .filter(|item_id| deleted.remove(item_id))
                    .collect())
            })
        })
        .await
    }

    async fn clear_expired(&self, now_ms: i64) -> P2pMailboxResult<usize> {
        self.run_blocking("p2p mailbox clear_expired", move |store| {
            let mut conn = store.connection()?;
            conn.transaction::<_, diesel::result::Error, _>(|conn| {
                tenancy::enter_im_worker_role(conn)?;
                sql_query(clear_expired_sql())
                    .bind::<BigInt, _>(now_ms)
                    .execute(conn)
            })
            .map_err(|err| P2pMailboxError::Storage(format!("clear_expired: {err}")))
        })
        .await
    }

    async fn clear_expired_for_app(&self, app_id: i64, now_ms: i64) -> P2pMailboxResult<usize> {
        self.run_blocking("p2p mailbox clear_expired_for_app", move |store| {
            store.run_for_app(app_id, "clear_expired_for_app", |conn, tenant_id| {
                sql_query(clear_expired_for_app_sql())
                    .bind::<BigInt, _>(app_id)
                    .bind::<BigInt, _>(now_ms)
                    .bind::<SqlUuid, _>(tenant_id)
                    .execute(conn)
            })
        })
        .await
    }

    async fn count_size(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: Option<i64>,
    ) -> P2pMailboxResult<(usize, u64)> {
        self.run_blocking("p2p mailbox count_size", move |store| {
            store.run_for_app(app_id, "count_size", |conn, tenant_id| {
                let row = if let Some(device_id) = target_device_id {
                    sql_query(count_size_for_device_sql())
                        .bind::<BigInt, _>(app_id)
                        .bind::<BigInt, _>(target_account_id)
                        .bind::<BigInt, _>(device_id)
                        .bind::<SqlUuid, _>(tenant_id)
                        .get_result::<CountSizeRow>(conn)?
                } else {
                    sql_query(count_size_for_account_sql())
                        .bind::<BigInt, _>(app_id)
                        .bind::<BigInt, _>(target_account_id)
                        .bind::<SqlUuid, _>(tenant_id)
                        .get_result::<CountSizeRow>(conn)?
                };
                Ok((
                    row.item_count.max(0) as usize,
                    row.total_size_bytes.max(0) as u64,
                ))
            })
        })
        .await
    }

    async fn existing_item_ids(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<Vec<String>> {
        self.run_blocking("p2p mailbox existing_item_ids", move |store| {
            store.run_for_app(app_id, "existing_item_ids", |conn, tenant_id| {
                let mut existing = Vec::new();
                for item_id in &item_ids {
                    let rows = sql_query(select_item_id_sql())
                        .bind::<BigInt, _>(app_id)
                        .bind::<BigInt, _>(target_account_id)
                        .bind::<BigInt, _>(target_device_id)
                        .bind::<Text, _>(item_id)
                        .bind::<SqlUuid, _>(tenant_id)
                        .load::<ItemIdRow>(conn)?;
                    existing.extend(rows.into_iter().map(|row| row.item_id));
                }
                Ok(existing)
            })
        })
        .await
    }
}

/// Checks the current tenant binding and takes a shared lock against a concurrent device revoke.
fn authorize_platform_sender(
    conn: &mut DbConnection,
    tenant: Uuid,
    app: i64,
    account: i64,
    device: i64,
    clock: &dyn Clock,
) -> P2pMailboxResult<()> {
    let authority = sql_query("SELECT mp_im.authorize_mailbox_sender($1,$2,$3,$4) AS allowed")
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(app)
        .bind::<BigInt, _>(account)
        .bind::<BigInt, _>(device)
        .get_result::<SenderAuthority>(conn)
        .map_err(|_| {
            tracing::warn!("platform mailbox sender lookup failed");
            P2pMailboxError::SenderAuthorityUnavailable
        })?;
    tracing::debug!(
        allowed = authority.allowed,
        "platform mailbox sender checked"
    );
    if !authority.allowed {
        return Err(P2pMailboxError::SenderDenied);
    }
    let scope = PeerCertificateScope {
        tenant,
        app,
        account,
        device,
    };
    let proof = read_registered_certificate(conn, scope).map_err(|_| {
        tracing::warn!("mailbox sender proof lookup failed");
        P2pMailboxError::SenderAuthorityUnavailable
    })?;
    if let Some(proof) = proof {
        let live =
            registered_certificate_is_active(conn, scope, &proof, clock.now()).map_err(|_| {
                tracing::warn!("mailbox sender proof status unavailable");
                P2pMailboxError::SenderAuthorityUnavailable
            })?;
        if !live {
            return Err(P2pMailboxError::SenderDenied);
        }
    }
    Ok(())
}

/// Serializes writes for one account, then checks the resulting usage before releasing its lock.
fn write_account_batch(
    conn: &mut DbConnection,
    tenant: Uuid,
    app: i64,
    account: i64,
    items: &[P2pMailboxItem],
    policy: P2pMailboxQuotaPolicy,
) -> P2pMailboxResult<()> {
    sql_query(
        "SELECT pg_advisory_xact_lock(hashtextextended(
            'mp_im.p2p_mailbox:' || $1::bigint::text || ':' || $2::bigint::text, 0))",
    )
    .bind::<BigInt, _>(app)
    .bind::<BigInt, _>(account)
    .execute(conn)?;
    for item in items {
        let refs = serde_json::to_string(&item.encrypted_file_refs).map_err(to_diesel_error)?;
        execute_upsert_item(conn, item, &refs)?;
    }
    let usage = sql_query(
        "SELECT sum(greatest(size_bytes, octet_length(encrypted_payload)::bigint))::bigint AS bytes
         FROM ab_im.p2p_mailbox_items
         WHERE app_id = $1 AND target_account_id = $2 AND tenant_id = $3 GROUP BY target_device_id",
    )
    .bind::<BigInt, _>(app)
    .bind::<BigInt, _>(account)
    .bind::<SqlUuid, _>(tenant)
    .load::<DeviceUsage>(conn)?;
    policy.check_usage(usage.into_iter().map(|device| device.bytes as u64))
}

fn row_to_item(row: MailboxItemRow) -> P2pMailboxItem {
    let encrypted_file_refs = serde_json::from_str(&row.encrypted_file_refs).unwrap_or_default();
    P2pMailboxItem {
        app_id: row.app_id,
        item_id: row.item_id,
        sender_account_id: row.sender_account_id,
        sender_device_id: row.sender_device_id,
        target_account_id: row.target_account_id,
        target_device_id: row.target_device_id,
        payload_type: row.payload_type,
        encrypted_payload: row.encrypted_payload,
        encrypted_file_refs,
        size_bytes: row.size_bytes.max(0) as u64,
        route: row.route,
        delivery_state: row.delivery_state,
        trace_id: row.trace_id,
        created_at: row.created_at,
        expires_at: row.expires_at,
    }
}

fn to_diesel_error(error: serde_json::Error) -> diesel::result::Error {
    diesel::result::Error::SerializationError(Box::new(error))
}

fn execute_upsert_item(
    conn: &mut DbConnection,
    item: &P2pMailboxItem,
    encrypted_file_refs: &str,
) -> Result<usize, diesel::result::Error> {
    {
        sql_query(
            "INSERT INTO ab_im.p2p_mailbox_items (\
                app_id, item_id, sender_account_id, sender_device_id,\
                target_account_id, target_device_id, payload_type, encrypted_payload,\
                encrypted_file_refs, size_bytes, route, delivery_state, trace_id,\
                created_at, expires_at\
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)\
            ON CONFLICT (app_id, target_account_id, target_device_id, item_id) DO UPDATE SET \
                sender_account_id = EXCLUDED.sender_account_id,\
                sender_device_id = EXCLUDED.sender_device_id,\
                payload_type = EXCLUDED.payload_type,\
                encrypted_payload = EXCLUDED.encrypted_payload,\
                encrypted_file_refs = EXCLUDED.encrypted_file_refs,\
                size_bytes = EXCLUDED.size_bytes,\
                route = EXCLUDED.route,\
                delivery_state = EXCLUDED.delivery_state,\
                trace_id = EXCLUDED.trace_id,\
                created_at = EXCLUDED.created_at,\
                expires_at = EXCLUDED.expires_at",
        )
        .bind::<BigInt, _>(item.app_id)
        .bind::<Text, _>(&item.item_id)
        .bind::<BigInt, _>(item.sender_account_id)
        .bind::<BigInt, _>(item.sender_device_id)
        .bind::<BigInt, _>(item.target_account_id)
        .bind::<BigInt, _>(item.target_device_id)
        .bind::<Integer, _>(item.payload_type)
        .bind::<PayloadSqlType, _>(&item.encrypted_payload)
        .bind::<Text, _>(encrypted_file_refs)
        .bind::<BigInt, _>(item.size_bytes as i64)
        .bind::<Integer, _>(item.route)
        .bind::<Integer, _>(item.delivery_state)
        .bind::<Text, _>(&item.trace_id)
        .bind::<BigInt, _>(item.created_at)
        .bind::<BigInt, _>(item.expires_at)
        .execute(conn)
    }
}

fn select_pull_sql(limit: usize) -> diesel::query_builder::SqlQuery {
    let sql = format!(
        "SELECT app_id, item_id, sender_account_id, sender_device_id, \
            target_account_id, target_device_id, payload_type, encrypted_payload, \
            encrypted_file_refs, size_bytes, route, delivery_state, trace_id, \
            created_at, expires_at \
         FROM ab_im.p2p_mailbox_items \
         WHERE app_id = $1 AND target_account_id = $2 AND target_device_id = $3 AND expires_at > $4 AND tenant_id = $5 \
            AND ($6 OR payload_type <> $7) \
         ORDER BY created_at ASC, item_id ASC LIMIT {}",
        limit.max(1)
    );
    sql_query(sql)
}

fn delete_item_sql() -> &'static str {
    {
        "DELETE FROM ab_im.p2p_mailbox_items \
            WHERE app_id = $1 AND target_account_id = $2 AND target_device_id = $3 AND item_id = ANY($4) AND tenant_id = $5 \
            RETURNING item_id"
    }
}

fn clear_expired_sql() -> &'static str {
    {
        "DELETE FROM ab_im.p2p_mailbox_items WHERE expires_at <= $1"
    }
}

fn clear_expired_for_app_sql() -> &'static str {
    {
        "DELETE FROM ab_im.p2p_mailbox_items WHERE app_id = $1 AND expires_at <= $2 AND tenant_id = $3"
    }
}

fn count_size_for_device_sql() -> &'static str {
    {
        "SELECT COUNT(*)::BIGINT AS item_count, COALESCE(SUM(size_bytes), 0)::BIGINT AS total_size_bytes \
            FROM ab_im.p2p_mailbox_items WHERE app_id = $1 AND target_account_id = $2 AND target_device_id = $3 AND tenant_id = $4"
    }
}

fn count_size_for_account_sql() -> &'static str {
    {
        "SELECT COUNT(*)::BIGINT AS item_count, COALESCE(SUM(size_bytes), 0)::BIGINT AS total_size_bytes \
            FROM ab_im.p2p_mailbox_items WHERE app_id = $1 AND target_account_id = $2 AND tenant_id = $3"
    }
}

fn select_item_id_sql() -> &'static str {
    {
        "SELECT item_id FROM ab_im.p2p_mailbox_items \
            WHERE app_id = $1 AND target_account_id = $2 AND target_device_id = $3 AND item_id = $4 AND tenant_id = $5"
    }
}
