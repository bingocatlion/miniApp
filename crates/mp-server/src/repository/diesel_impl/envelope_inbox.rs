//! PostgreSQL read side of the device inbox for message envelope v2.

use diesel::sql_types::{Array, BigInt, Binary, Integer, Nullable, SmallInt, Text, Uuid};
use diesel::{OptionalExtension, PgConnection, QueryableByName, RunQueryDsl};
use im_protocol::protocol::{
    qts_entry, DeviceUpdate, MessageEnvelope, MessageKey, QtsEntry, QtsGap, StoredMessage,
    ToDevicePayload,
};
use prost::Message;

use super::TenantTx;
use crate::repository::{AuthSessionScope, RepositoryError};

const DEFAULT_PAGE_SIZE: i32 = 100;
const MAX_PAGE_SIZE: i32 = 500;

// Persisted delivery kinds in 0101_im_envelope_sync.
const MESSAGE: i16 = 1;
const TO_DEVICE: i16 = 2;
const GAP: i16 = 3;
const DEVICE_UPDATE: i16 = 4;

/// Ordered device entries and the cursor interval covered by the page.
pub struct DeviceInboxPage {
    pub entries: Vec<QtsEntry>,
    pub covered_qts: i64,
    pub head_qts: i64,
    pub has_more: bool,
}

/// Reads a device inbox from the exact tenant, app, user and device scope.
pub fn read_device_inbox(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    after_qts: i64,
    limit: i32,
) -> Result<DeviceInboxPage, RepositoryError> {
    if after_qts < 0 {
        return Err(RepositoryError::Validation(
            "PERSISTENT_TIMESTAMP_INVALID".into(),
        ));
    }
    if limit < 0 {
        return Err(RepositoryError::Validation("LIMIT_INVALID".into()));
    }
    let limit = if limit == 0 {
        DEFAULT_PAGE_SIZE
    } else {
        limit.min(MAX_PAGE_SIZE)
    };
    tracing::debug!(
        app_id = scope.app_id,
        after_qts,
        limit,
        "reading IM device inbox"
    );

    with_inbox_scope(conn, scope, |tx| {
        let head_qts = diesel::sql_query(
            "SELECT last_qts FROM ab_im.im_device_qts
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .get_result::<InboxHead>(tx)
        .optional()?
        .map_or(0, |head| head.last_qts);
        if after_qts > head_qts {
            return Err(RepositoryError::Validation("SYNC_POSITION_AHEAD".into()));
        }
        let mut rows = diesel::sql_query(
            "SELECT e.qts, e.date_ms, e.kind, e.gap, p.sender_user_id, p.sender_device_id,
                    p.conv_seq, p.random_id, p.event_type, p.txn_id, p.body
             FROM ab_im.im_qts_entries e
             LEFT JOIN ab_im.im_qts_payloads p
               ON (p.tenant_id, p.app_id, p.payload_id, p.kind)
                = (e.tenant_id, e.app_id, e.payload_id, e.kind)
             WHERE e.tenant_id = $1 AND e.app_id = $2 AND e.user_id = $3 AND e.device_id = $4
               AND e.qts > $5 AND e.qts <= $6
             ORDER BY e.qts LIMIT $7",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .bind::<BigInt, _>(after_qts)
        .bind::<BigInt, _>(head_qts)
        .bind::<BigInt, _>(i64::from(limit) + 1)
        .load::<InboxRow>(tx)?;
        let has_more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let covered_qts = if has_more {
            rows.last().map_or(head_qts, |row| row.qts)
        } else {
            head_qts
        };
        let entries = rows
            .into_iter()
            .map(|row| row.into_entry(scope.user_id))
            .collect::<Result<Vec<_>, _>>()?;

        tracing::debug!(
            app_id = scope.app_id,
            head_qts,
            covered_qts,
            has_more,
            entries = entries.len(),
            "read IM device inbox"
        );
        Ok(DeviceInboxPage {
            entries,
            covered_qts,
            head_qts,
            has_more,
        })
    })
}

/// Confirms device inbox entries through a cursor already delivered on this connection.
pub fn ack_device_inbox(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    max_qts: i64,
    delivered_qts: Option<i64>,
) -> Result<i32, RepositoryError> {
    tracing::debug!(
        app_id = scope.app_id,
        max_qts,
        ?delivered_qts,
        "confirming IM device inbox"
    );
    with_inbox_scope(conn, scope, |tx| {
        if max_qts <= 0 {
            return Ok(0);
        }
        let cursor = diesel::sql_query(
            "SELECT last_qts, acked_qts FROM ab_im.im_device_qts
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4
             FOR UPDATE",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .get_result::<InboxCursor>(tx)
        .optional()?;
        let Some(cursor) = cursor else {
            return Ok(0);
        };
        if max_qts <= cursor.acked_qts {
            return Ok(0);
        }
        if max_qts > cursor.last_qts || delivered_qts.is_none_or(|delivered| max_qts > delivered) {
            return Err(RepositoryError::Validation(
                "QTS_ACK_BEYOND_DELIVERED".into(),
            ));
        }

        let removed = diesel::sql_query(
            "WITH removed AS (
                 DELETE FROM ab_im.im_qts_entries
                 WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4 AND qts <= $5
                 RETURNING payload_id
             )
             SELECT count(*)::integer AS acked,
                    coalesce(array_agg(DISTINCT payload_id) FILTER (WHERE payload_id IS NOT NULL),
                             ARRAY[]::bigint[]) AS payload_ids
             FROM removed",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .bind::<BigInt, _>(max_qts)
        .get_result::<RemovedEntries>(tx)?;

        diesel::sql_query(
            "UPDATE ab_im.im_device_qts
             SET acked_qts = $5, updated_at = greatest(updated_at, now())
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .bind::<BigInt, _>(max_qts)
        .execute(tx)?;

        diesel::sql_query(
            "DELETE FROM ab_im.im_qts_payloads p
             WHERE p.tenant_id = $1 AND p.app_id = $2 AND p.payload_id = ANY($3)
               AND NOT EXISTS (
                   SELECT 1 FROM ab_im.im_qts_entries e
                   WHERE (e.tenant_id, e.app_id, e.payload_id) = (p.tenant_id, p.app_id, p.payload_id)
               )",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<Array<BigInt>, _>(removed.payload_ids)
        .execute(tx)?;
        tracing::debug!(
            app_id = scope.app_id,
            acked_qts = max_qts,
            acked = removed.acked,
            "confirmed IM device inbox"
        );
        Ok(removed.acked)
    })
}

/// Executes inbox queries with the tenant bound to the verified app and device identity.
fn with_inbox_scope<T>(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    operation: impl FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
) -> Result<T, RepositoryError> {
    scope.validate().map_err(RepositoryError::Validation)?;
    if scope.tenant_id.is_nil() {
        return Err(RepositoryError::Validation(
            "tenant_id must not be nil".into(),
        ));
    }
    TenantTx::run_for_app(conn, scope.app_id, |tx, tenant_id| {
        if tenant_id != scope.tenant_id {
            return Err(RepositoryError::Validation("IM app scope mismatch".into()));
        }
        operation(tx)
    })
}

#[derive(QueryableByName)]
struct InboxHead {
    #[diesel(sql_type = BigInt)]
    last_qts: i64,
}

#[derive(QueryableByName)]
struct InboxCursor {
    #[diesel(sql_type = BigInt)]
    last_qts: i64,
    #[diesel(sql_type = BigInt)]
    acked_qts: i64,
}

#[derive(QueryableByName)]
struct RemovedEntries {
    #[diesel(sql_type = Integer)]
    acked: i32,
    #[diesel(sql_type = Array<BigInt>)]
    payload_ids: Vec<i64>,
}

#[derive(QueryableByName)]
struct InboxRow {
    #[diesel(sql_type = BigInt)]
    qts: i64,
    #[diesel(sql_type = BigInt)]
    date_ms: i64,
    #[diesel(sql_type = SmallInt)]
    kind: i16,
    #[diesel(sql_type = Nullable<Binary>)]
    gap: Option<Vec<u8>>,
    #[diesel(sql_type = Nullable<BigInt>)]
    sender_user_id: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    sender_device_id: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    conv_seq: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    random_id: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    event_type: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    txn_id: Option<String>,
    #[diesel(sql_type = Nullable<Binary>)]
    body: Option<Vec<u8>>,
}

impl InboxRow {
    /// Reconstructs the wire variant from a delivery row and its same-scope payload.
    fn into_entry(self, user_id: i64) -> Result<QtsEntry, RepositoryError> {
        let kind = match self.kind {
            MESSAGE => {
                let envelope = decode::<MessageEnvelope>(required(self.body)?)?;
                let sender_user_id = required(self.sender_user_id)?;
                qts_entry::Kind::Message(StoredMessage {
                    key: Some(MessageKey {
                        conv_seq: required(self.conv_seq)?,
                        author_user_id: sender_user_id,
                        random_id: required(self.random_id)?,
                    }),
                    date_ms: self.date_ms,
                    mentioned: envelope.mentioned_user_ids.contains(&user_id),
                    out: sender_user_id == user_id,
                    envelope: Some(envelope),
                    annotations: None,
                })
            }
            TO_DEVICE => qts_entry::Kind::ToDevice(ToDevicePayload {
                sender_user_id: required(self.sender_user_id)?,
                sender_device_id: required(self.sender_device_id)?,
                event_type: required(self.event_type)?,
                content: required(self.body)?,
                txn_id: required(self.txn_id)?,
            }),
            GAP => qts_entry::Kind::Gap(decode::<QtsGap>(required(self.gap)?)?),
            DEVICE_UPDATE => qts_entry::Kind::DeviceUpdate(DeviceUpdate {
                r#type: required(self.event_type)?,
                data: required(self.body)?,
            }),
            _ => {
                return Err(RepositoryError::Internal(
                    "unknown IM inbox entry kind".into(),
                ))
            }
        };
        Ok(QtsEntry {
            qts: self.qts,
            date_ms: self.date_ms,
            kind: Some(kind),
        })
    }
}

/// Rejects incomplete rows before a caller can advance their cursor past the entry.
fn required<T>(value: Option<T>) -> Result<T, RepositoryError> {
    value.ok_or_else(|| RepositoryError::Internal("incomplete IM inbox payload".into()))
}

/// Decodes stored protobuf without logging data or forwarding parse details to the client.
fn decode<T: Message + Default>(body: Vec<u8>) -> Result<T, RepositoryError> {
    T::decode(body.as_slice())
        .map_err(|_| RepositoryError::Serialization("invalid IM inbox protobuf".into()))
}
