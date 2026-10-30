//! Diesel-backed P2P mailbox storage.
//!
//! The mailbox stores only encrypted envelopes. Backend persistence is scoped by
//! `(app_id, target_account_id, target_device_id, item_id)` so one account with
//! multiple devices can keep independent offline queues.

use super::traits::{P2pMailboxError, P2pMailboxResult, P2pMailboxStore};
use super::{P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxState};
use async_trait::async_trait;
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, PooledConnection};
use diesel::sql_types::{BigInt, Integer, Text};
use diesel::{sql_query, QueryableByName, RunQueryDsl};

use crate::db::{DbConnection, DbPool};

type PooledConn = PooledConnection<ConnectionManager<DbConnection>>;

#[cfg(feature = "diesel-backend")]
type PayloadSqlType = diesel::sql_types::Bytea;

/// Canonical SQL DDL for the `p2p_mailbox_items` table.
pub const P2P_MAILBOX_ITEMS_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS p2p_mailbox_items (
    app_id BIGINT NOT NULL,
    item_id VARCHAR(128) NOT NULL,
    sender_account_id BIGINT NOT NULL,
    sender_device_id BIGINT NOT NULL,
    target_account_id BIGINT NOT NULL,
    target_device_id BIGINT NOT NULL,
    payload_type INTEGER NOT NULL,
    encrypted_payload BLOB NOT NULL,
    encrypted_file_refs TEXT NOT NULL DEFAULT '[]',
    size_bytes BIGINT NOT NULL,
    route INTEGER NOT NULL,
    delivery_state INTEGER NOT NULL,
    trace_id VARCHAR(128) NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    PRIMARY KEY (app_id, target_account_id, target_device_id, item_id)
);
CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_target
    ON p2p_mailbox_items(app_id, target_account_id, target_device_id, created_at);
CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_expiry
    ON p2p_mailbox_items(app_id, expires_at);
CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_sender
    ON p2p_mailbox_items(app_id, sender_account_id, sender_device_id);
"#;

/// Field list that every SQL backend must expose.
pub const P2P_MAILBOX_ITEMS_COLUMNS: &[&str] = &[
    "app_id",
    "item_id",
    "sender_account_id",
    "sender_device_id",
    "target_account_id",
    "target_device_id",
    "payload_type",
    "encrypted_payload",
    "encrypted_file_refs",
    "size_bytes",
    "route",
    "delivery_state",
    "trace_id",
    "created_at",
    "expires_at",
];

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

/// SQL-backed P2P mailbox store.
#[derive(Clone)]
pub struct DieselP2pMailboxStore {
    pool: DbPool,
}

impl DieselP2pMailboxStore {
    /// Create a Diesel mailbox store and ensure the mailbox table exists.
    pub fn new(pool: DbPool) -> P2pMailboxResult<Self> {
        let store = Self { pool };
        store.ensure_schema()?;
        Ok(store)
    }

    fn ensure_schema(&self) -> P2pMailboxResult<()> {
        let mut conn = self.connection()?;

        {
            for ddl in [
                create_table_sql(),
                create_target_index_sql(),
                create_expiry_index_sql(),
                create_sender_index_sql(),
            ] {
                conn.batch_execute(ddl).map_err(|err| {
                    P2pMailboxError::Storage(format!("ensure p2p mailbox schema: {err}"))
                })?;
            }
            Ok(())
        }
    }

    fn connection(&self) -> P2pMailboxResult<PooledConn> {
        let mut conn = self
            .pool
            .get()
            .map_err(|err| P2pMailboxError::Storage(format!("mailbox pool: {err}")))?;
        let _ = &mut conn;
        Ok(conn)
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

    fn with_conn<T, F>(&self, op: &str, mut f: F) -> P2pMailboxResult<T>
    where
        F: FnMut(&mut DbConnection) -> Result<T, diesel::result::Error>,
    {
        {
            let mut conn = self.connection()?;
            f(&mut conn).map_err(|err| P2pMailboxError::Storage(format!("{op}: {err}")))
        }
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
}

#[async_trait]
impl P2pMailboxStore for DieselP2pMailboxStore {
    async fn put_batch(&self, items: Vec<P2pMailboxItem>) -> P2pMailboxResult<()> {
        for item in &items {
            Self::validate_item(item)?;
        }
        self.run_blocking("p2p mailbox put_batch", move |store| {
            store.with_conn("put_batch", |conn| {
                for item in &items {
                    let encrypted_file_refs = serde_json::to_string(&item.encrypted_file_refs)
                        .map_err(to_diesel_error)?;
                    execute_upsert_item(conn, item, &encrypted_file_refs)?;
                }
                Ok(())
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
            store.with_conn("pull", |conn| {
                select_pull_sql(query.limit)
                    .bind::<BigInt, _>(query.app_id)
                    .bind::<BigInt, _>(query.target_account_id)
                    .bind::<BigInt, _>(query.target_device_id)
                    .bind::<BigInt, _>(query.now_ms)
                    .load::<MailboxItemRow>(conn)
                    .map(|rows| rows.into_iter().map(row_to_item).collect())
            })
        })
        .await
    }

    async fn ack_delete(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<usize> {
        self.run_blocking("p2p mailbox ack_delete", move |store| {
            store.with_conn("ack_delete", |conn| {
                let mut deleted = 0;
                for item_id in &item_ids {
                    deleted += sql_query(delete_item_sql())
                        .bind::<BigInt, _>(app_id)
                        .bind::<BigInt, _>(target_account_id)
                        .bind::<BigInt, _>(target_device_id)
                        .bind::<Text, _>(item_id)
                        .execute(conn)?;
                }
                Ok(deleted)
            })
        })
        .await
    }

    async fn clear_expired(&self, now_ms: i64) -> P2pMailboxResult<usize> {
        self.run_blocking("p2p mailbox clear_expired", move |store| {
            store.with_conn("clear_expired", |conn| {
                sql_query(clear_expired_sql())
                    .bind::<BigInt, _>(now_ms)
                    .execute(conn)
            })
        })
        .await
    }

    async fn clear_expired_for_app(&self, app_id: i64, now_ms: i64) -> P2pMailboxResult<usize> {
        self.run_blocking("p2p mailbox clear_expired_for_app", move |store| {
            store.with_conn("clear_expired_for_app", |conn| {
                sql_query(clear_expired_for_app_sql())
                    .bind::<BigInt, _>(app_id)
                    .bind::<BigInt, _>(now_ms)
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
            store.with_conn("count_size", |conn| {
                let row = if let Some(device_id) = target_device_id {
                    sql_query(count_size_for_device_sql())
                        .bind::<BigInt, _>(app_id)
                        .bind::<BigInt, _>(target_account_id)
                        .bind::<BigInt, _>(device_id)
                        .get_result::<CountSizeRow>(conn)?
                } else {
                    sql_query(count_size_for_account_sql())
                        .bind::<BigInt, _>(app_id)
                        .bind::<BigInt, _>(target_account_id)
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
            store.with_conn("existing_item_ids", |conn| {
                let mut existing = Vec::new();
                for item_id in &item_ids {
                    let rows = sql_query(select_item_id_sql())
                        .bind::<BigInt, _>(app_id)
                        .bind::<BigInt, _>(target_account_id)
                        .bind::<BigInt, _>(target_device_id)
                        .bind::<Text, _>(item_id)
                        .load::<ItemIdRow>(conn)?;
                    existing.extend(rows.into_iter().map(|row| row.item_id));
                }
                Ok(existing)
            })
        })
        .await
    }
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

fn create_table_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "CREATE TABLE IF NOT EXISTS p2p_mailbox_items (\
            app_id BIGINT NOT NULL,\
            item_id VARCHAR(128) NOT NULL,\
            sender_account_id BIGINT NOT NULL,\
            sender_device_id BIGINT NOT NULL,\
            target_account_id BIGINT NOT NULL,\
            target_device_id BIGINT NOT NULL,\
            payload_type INTEGER NOT NULL,\
            encrypted_payload BYTEA NOT NULL,\
            encrypted_file_refs TEXT NOT NULL DEFAULT '[]',\
            size_bytes BIGINT NOT NULL,\
            route INTEGER NOT NULL,\
            delivery_state INTEGER NOT NULL,\
            trace_id VARCHAR(128) NOT NULL,\
            created_at BIGINT NOT NULL,\
            expires_at BIGINT NOT NULL,\
            PRIMARY KEY (app_id, target_account_id, target_device_id, item_id)\
        )";
    }
}

fn create_target_index_sql() -> &'static str {
    {
        return "CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_target \
            ON p2p_mailbox_items(app_id, target_account_id, target_device_id, created_at)";
    }
}

fn create_expiry_index_sql() -> &'static str {
    {
        return "CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_expiry \
            ON p2p_mailbox_items(app_id, expires_at)";
    }
}

fn create_sender_index_sql() -> &'static str {
    {
        return "CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_sender \
            ON p2p_mailbox_items(app_id, sender_account_id, sender_device_id)";
    }
}

fn execute_upsert_item(
    conn: &mut DbConnection,
    item: &P2pMailboxItem,
    encrypted_file_refs: &str,
) -> Result<usize, diesel::result::Error> {
    #[cfg(feature = "diesel-backend")]
    {
        return sql_query(
            "INSERT INTO p2p_mailbox_items (\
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
        .execute(conn);
    }
}

fn select_pull_sql(limit: usize) -> diesel::query_builder::SqlQuery {
    #[cfg(feature = "diesel-backend")]
    let sql = format!(
        "SELECT app_id, item_id, sender_account_id, sender_device_id, \
            target_account_id, target_device_id, payload_type, encrypted_payload, \
            encrypted_file_refs, size_bytes, route, delivery_state, trace_id, \
            created_at, expires_at \
         FROM p2p_mailbox_items \
         WHERE app_id = $1 AND target_account_id = $2 AND target_device_id = $3 AND expires_at > $4 \
         ORDER BY created_at ASC, item_id ASC LIMIT {}",
        limit.max(1)
    );
    sql_query(sql)
}

fn delete_item_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "DELETE FROM p2p_mailbox_items \
            WHERE app_id = $1 AND target_account_id = $2 AND target_device_id = $3 AND item_id = $4";
    }
}

fn clear_expired_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "DELETE FROM p2p_mailbox_items WHERE expires_at <= $1";
    }
}

fn clear_expired_for_app_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "DELETE FROM p2p_mailbox_items WHERE app_id = $1 AND expires_at <= $2";
    }
}

fn count_size_for_device_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "SELECT COUNT(*)::BIGINT AS item_count, COALESCE(SUM(size_bytes), 0)::BIGINT AS total_size_bytes \
            FROM p2p_mailbox_items WHERE app_id = $1 AND target_account_id = $2 AND target_device_id = $3";
    }
}

fn count_size_for_account_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "SELECT COUNT(*)::BIGINT AS item_count, COALESCE(SUM(size_bytes), 0)::BIGINT AS total_size_bytes \
            FROM p2p_mailbox_items WHERE app_id = $1 AND target_account_id = $2";
    }
}

fn select_item_id_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "SELECT item_id FROM p2p_mailbox_items \
            WHERE app_id = $1 AND target_account_id = $2 AND target_device_id = $3 AND item_id = $4";
    }
}
