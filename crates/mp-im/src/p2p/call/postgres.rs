//! PostgreSQL adapter for P2P call storage.

use async_trait::async_trait;
use im_protocol::protocol::P2pCallDeviceTarget;
use prost::Message;
use std::{collections::BTreeMap, sync::Arc};
use uuid::Uuid;

use super::{
    ensure_call_revision, map_mailbox_error, validate_call_state_record,
    validate_call_state_transition, P2pCallError, P2pCallResult, P2pCallStateRecord,
    P2pCallStateStore,
};
use crate::p2p::mailbox::{
    postgres::write_terminal_batch, P2pMailboxItem, P2pMailboxService, P2pMailboxStore,
};

use crate::envelope::rpc::PgPool;
use crate::tenancy;
use diesel::r2d2::{ConnectionManager, PooledConnection};
use diesel::sql_types::{BigInt, Nullable, Text, Uuid as SqlUuid};
use diesel::PgConnection as DbConnection;
use diesel::{sql_query, OptionalExtension, QueryableByName, RunQueryDsl};

type PooledConn = PooledConnection<ConnectionManager<DbConnection>>;
const EXPIRY_BATCH_LIMIT: usize = 1_000;
type CallStatePayloadSqlType = diesel::sql_types::Bytea;

#[derive(Debug, QueryableByName)]
struct CallStateRow {
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = Text)]
    call_id: String,
    #[diesel(sql_type = BigInt)]
    caller_account_id: i64,
    #[diesel(sql_type = BigInt)]
    caller_device_id: i64,
    #[diesel(sql_type = CallStatePayloadSqlType)]
    targets_proto: Vec<u8>,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = BigInt)]
    updated_at: i64,
}

impl CallStateRow {
    fn into_record(self) -> P2pCallResult<P2pCallStateRecord> {
        let targets = decode_call_targets(&self.targets_proto)?;
        Ok(P2pCallStateRecord {
            call_id: self.call_id,
            app_id: self.app_id,
            caller_account_id: self.caller_account_id,
            caller_device_id: self.caller_device_id,
            targets,
            state: self.state,
            updated_at: self.updated_at,
        })
    }
}

/// SQL-backed P2P call lifecycle state store.
#[derive(Clone)]
pub struct DieselP2pCallStateStore {
    pool: PgPool,
    cleanup_hosts: Option<Arc<BTreeMap<i64, Uuid>>>,
}

impl DieselP2pCallStateStore {
    /// Opens the call-state repository against the IM schema installed by migrations.
    pub fn new(pool: PgPool) -> P2pCallResult<Self> {
        let store = Self {
            pool,
            cleanup_hosts: None,
        };
        sql_query("SELECT 1 FROM ab_im.p2p_call_states LIMIT 0")
            .execute(&mut store.connection()?)
            .map_err(|err| P2pCallError::Storage(format!("check call state migration: {err}")))?;
        Ok(store)
    }

    /// Limits standalone cleanup to the gateway's configured tenant and application pairs.
    pub fn with_cleanup_hosts(mut self, hosts: BTreeMap<i64, Uuid>) -> Self {
        self.cleanup_hosts = Some(Arc::new(hosts));
        self
    }

    /// Pins the app's mapped tenant for the entire call-state operation.
    fn run_for_app<T>(
        &self,
        app_id: i64,
        operation: &'static str,
        query: impl FnOnce(&mut DbConnection, uuid::Uuid) -> Result<T, diesel::result::Error>,
    ) -> P2pCallResult<T> {
        let mut conn = self.connection()?;
        tenancy::run_for_app(
            &mut conn,
            app_id,
            |_| P2pCallError::Storage("call app is not bound to a tenant".into()),
            |conn, tenant_id| query(conn, tenant_id).map_err(P2pCallError::from),
        )
        .map_err(|err| P2pCallError::Storage(format!("{operation}: {err}")))
    }

    fn connection(&self) -> P2pCallResult<PooledConn> {
        self.pool
            .get()
            .map_err(|err| P2pCallError::Storage(format!("call state pool: {err}")))
    }

    async fn run_blocking<T, F>(&self, op: &'static str, f: F) -> P2pCallResult<T>
    where
        T: Send + 'static,
        F: FnOnce(Self) -> P2pCallResult<T> + Send + 'static,
    {
        let store = self.clone();
        tokio::task::spawn_blocking(move || f(store))
            .await
            .map_err(|err| P2pCallError::Storage(format!("{op} join failed: {err}")))?
    }
}

#[async_trait]
impl P2pCallStateStore for DieselP2pCallStateStore {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> P2pCallResult<()> {
        validate_call_state_record(&record)?;
        self.run_blocking("upsert p2p call state", move |store| {
            let targets_proto = encode_call_targets(&record.targets);
            store.run_for_app(record.app_id, "upsert p2p call state", |conn, _| {
                execute_call_state_upsert(conn, &record, &targets_proto).map(|_| ())
            })
        })
        .await
    }

    async fn get_call_state(
        &self,
        app_id: i64,
        call_id: &str,
    ) -> P2pCallResult<Option<P2pCallStateRecord>> {
        let call_id = call_id.to_string();
        self.run_blocking("get p2p call state", move |store| {
            store
                .run_for_app(app_id, "get p2p call state", |conn, tenant| {
                    load_call_state_row(conn, app_id, &call_id, tenant)
                })?
                .map(CallStateRow::into_record)
                .transpose()
        })
        .await
    }

    async fn transition_call_state(
        &self,
        app_id: i64,
        call_id: &str,
        expected_state: &str,
        next_state: &str,
        now_ms: i64,
    ) -> P2pCallResult<P2pCallStateRecord> {
        validate_call_state_transition(app_id, call_id, expected_state, next_state)?;
        let call_id = call_id.to_string();
        let expected_state = expected_state.to_string();
        let next_state = next_state.to_string();
        self.run_blocking("transition p2p call state", move |store| {
            let (updated, row) =
                store.run_for_app(app_id, "transition p2p call state", |conn, tenant| {
                    if let Some(row) = execute_call_state_transition(
                        conn,
                        app_id,
                        &call_id,
                        &expected_state,
                        &next_state,
                        now_ms,
                        tenant,
                    )? {
                        Ok((true, Some(row)))
                    } else {
                        Ok((false, load_call_state_row(conn, app_id, &call_id, tenant)?))
                    }
                })?;
            let Some(row) = row else {
                return Err(P2pCallError::NotFound(call_id));
            };
            let record = row.into_record()?;
            if !updated {
                return Err(P2pCallError::InvalidRequest(format!(
                    "call state changed from expected {expected_state} to {}",
                    record.state
                )));
            }
            Ok(record)
        })
        .await
    }

    /// Shares one tenant transaction between the exact call revision and its mailbox rows.
    async fn commit_terminal<M: P2pMailboxStore>(
        &self,
        expected: P2pCallStateRecord,
        next: P2pCallStateRecord,
        _mailbox: &P2pMailboxService<M>,
        mut items: Vec<P2pMailboxItem>,
    ) -> P2pCallResult<()> {
        self.run_blocking("commit terminal call", move |store| {
            let app_id = expected.app_id;
            let mut conn = store.connection()?;
            let tenant = tenancy::resolve_app_tenant(&mut conn, app_id)
                .map_err(|err| P2pCallError::Storage(err.to_string()))?
                .ok_or_else(|| P2pCallError::Storage("call app is not bound to a tenant".into()))?;
            tenancy::run_for_tenant(&mut conn, tenant, |conn| {
                let current = sql_query(format!("{} FOR UPDATE", select_call_state_sql()))
                    .bind::<BigInt, _>(app_id)
                    .bind::<Text, _>(&expected.call_id)
                    .bind::<SqlUuid, _>(tenant)
                    .get_result::<CallStateRow>(conn)
                    .optional()?
                    .map(CallStateRow::into_record)
                    .transpose()?;
                ensure_call_revision(current.as_ref(), &expected)?;
                write_terminal_batch(conn, tenant, app_id, &mut items)
                    .map_err(map_mailbox_error)?;
                execute_call_state_transition(
                    conn,
                    app_id,
                    &expected.call_id,
                    &expected.state,
                    &next.state,
                    next.updated_at,
                    tenant,
                )?
                .ok_or_else(|| P2pCallError::InvalidRequest("call changed before write".into()))?;
                Ok(())
            })
        })
        .await
    }

    /// Removes one bounded batch of expired call states for the authorized app.
    async fn clear_expired_call_states(
        &self,
        app_id: i64,
        updated_before_ms: i64,
    ) -> P2pCallResult<usize> {
        if app_id == 0 {
            return Err(P2pCallError::InvalidRequest(
                "app_id must be non-zero".to_string(),
            ));
        }
        self.run_blocking("clear expired p2p call states", move |store| {
            let delete = |conn: &mut DbConnection, tenant| {
                expire_call_state_batch(
                    conn,
                    updated_before_ms,
                    EXPIRY_BATCH_LIMIT,
                    Some((tenant, app_id)),
                )
            };
            if let Some(hosts) = &store.cleanup_hosts {
                let Some(&tenant) = hosts.get(&app_id) else {
                    return Ok(0);
                };
                let mut conn = store.connection()?;
                return tenancy::run_for_tenant(&mut conn, tenant, |conn| {
                    delete(conn, tenant).map_err(P2pCallError::from)
                });
            }
            store.run_for_app(app_id, "clear expired p2p call states", delete)
        })
        .await
    }
}

/// Deletes one expiry batch in an authorized host transaction or a fenced worker transaction.
///
/// The host scope is required on ordinary IM connections. A leased worker transaction may sweep
/// all rows visible to its database role by omitting the scope.
pub fn expire_call_state_batch(
    conn: &mut DbConnection,
    cutoff: i64,
    limit: usize,
    host: Option<(Uuid, i64)>,
) -> Result<usize, diesel::result::Error> {
    tracing::debug!(app_id = ?host.map(|(_, app)| app), cutoff, limit, "starting call state expiry batch");
    let deleted = sql_query(
        "WITH expired AS (
             SELECT tenant_id, app_id, call_id
             FROM ab_im.p2p_call_states
             WHERE updated_at < $1 AND ($3 IS NULL OR (tenant_id = $3 AND app_id = $4))
             ORDER BY updated_at, app_id, call_id
             LIMIT $2 FOR UPDATE SKIP LOCKED
         )
         DELETE FROM ab_im.p2p_call_states AS call USING expired
         WHERE call.tenant_id = expired.tenant_id
           AND call.app_id = expired.app_id
           AND call.call_id = expired.call_id",
    )
    .bind::<BigInt, _>(cutoff)
    .bind::<BigInt, _>(i64::try_from(limit).unwrap_or(i64::MAX))
    .bind::<Nullable<SqlUuid>, _>(host.map(|(tenant, _)| tenant))
    .bind::<Nullable<BigInt>, _>(host.map(|(_, app)| app))
    .execute(conn)?;
    tracing::debug!(deleted, "finished call state expiry batch");
    Ok(deleted)
}

/// Finds one call in its mapped app and tenant.
fn load_call_state_row(
    conn: &mut DbConnection,
    app_id: i64,
    call_id: &str,
    tenant: uuid::Uuid,
) -> Result<Option<CallStateRow>, diesel::result::Error> {
    sql_query(select_call_state_sql())
        .bind::<BigInt, _>(app_id)
        .bind::<Text, _>(call_id)
        .bind::<SqlUuid, _>(tenant)
        .get_result::<CallStateRow>(conn)
        .optional()
}

fn execute_call_state_upsert(
    conn: &mut DbConnection,
    record: &P2pCallStateRecord,
    targets_proto: &[u8],
) -> Result<usize, diesel::result::Error> {
    {
        sql_query(
            "INSERT INTO ab_im.p2p_call_states (\
                app_id, call_id, caller_account_id, caller_device_id,\
                targets_proto, state, updated_at\
            ) VALUES ($1,$2,$3,$4,$5,$6,$7)\
            ON CONFLICT (app_id, call_id) DO UPDATE SET \
                caller_account_id = EXCLUDED.caller_account_id,\
                caller_device_id = EXCLUDED.caller_device_id,\
                targets_proto = EXCLUDED.targets_proto,\
                state = EXCLUDED.state,\
                updated_at = EXCLUDED.updated_at",
        )
        .bind::<BigInt, _>(record.app_id)
        .bind::<Text, _>(&record.call_id)
        .bind::<BigInt, _>(record.caller_account_id)
        .bind::<BigInt, _>(record.caller_device_id)
        .bind::<CallStatePayloadSqlType, _>(targets_proto)
        .bind::<Text, _>(&record.state)
        .bind::<BigInt, _>(record.updated_at)
        .execute(conn)
    }
}

/// Changes only the expected state and returns the exact row written by that statement.
fn execute_call_state_transition(
    conn: &mut DbConnection,
    app_id: i64,
    call_id: &str,
    expected_state: &str,
    next_state: &str,
    now_ms: i64,
    tenant: uuid::Uuid,
) -> Result<Option<CallStateRow>, diesel::result::Error> {
    {
        sql_query(
            "UPDATE ab_im.p2p_call_states SET state = $1, updated_at = $2 \
            WHERE app_id = $3 AND call_id = $4 AND state = $5 AND tenant_id = $6 \
            RETURNING app_id, call_id, caller_account_id, caller_device_id, targets_proto, state, updated_at",
        )
        .bind::<Text, _>(next_state)
        .bind::<BigInt, _>(now_ms)
        .bind::<BigInt, _>(app_id)
        .bind::<Text, _>(call_id)
        .bind::<Text, _>(expected_state)
        .bind::<SqlUuid, _>(tenant)
        .get_result::<CallStateRow>(conn)
        .optional()
    }
}

fn select_call_state_sql() -> &'static str {
    {
        "SELECT app_id, call_id, caller_account_id, caller_device_id,\
            targets_proto, state, updated_at FROM ab_im.p2p_call_states \
            WHERE app_id = $1 AND call_id = $2 AND tenant_id = $3"
    }
}

fn encode_call_targets(targets: &[P2pCallDeviceTarget]) -> Vec<u8> {
    let mut encoded = Vec::new();
    for target in targets {
        let target_bytes = target.encode_to_vec();
        encoded.extend_from_slice(&(target_bytes.len() as u32).to_le_bytes());
        encoded.extend_from_slice(&target_bytes);
    }
    encoded
}

fn decode_call_targets(bytes: &[u8]) -> P2pCallResult<Vec<P2pCallDeviceTarget>> {
    let mut offset = 0;
    let mut targets = Vec::new();
    while offset < bytes.len() {
        let Some(length_bytes) = bytes.get(offset..offset + 4) else {
            return Err(P2pCallError::Storage(
                "decode call targets: truncated length".to_string(),
            ));
        };
        let length = u32::from_le_bytes(
            length_bytes
                .try_into()
                .map_err(|_| P2pCallError::Storage("decode call targets length".to_string()))?,
        ) as usize;
        offset += 4;
        let Some(target_bytes) = bytes.get(offset..offset + length) else {
            return Err(P2pCallError::Storage(
                "decode call targets: truncated target".to_string(),
            ));
        };
        let target = P2pCallDeviceTarget::decode(target_bytes)
            .map_err(|err| P2pCallError::Storage(format!("decode call target: {err}")))?;
        targets.push(target);
        offset += length;
    }
    Ok(targets)
}
