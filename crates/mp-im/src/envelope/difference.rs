//! Read-only snapshot combining the three message envelope v2 synchronization queues.

use diesel::sql_types::{BigInt, Text, Uuid};
use diesel::{PgConnection, QueryableByName, RunQueryDsl};
use im_protocol::protocol::{QtsEntry, StateEntry, SyncState, UkUpdate};

use super::inbox::{inbox_page_size, read_device_inbox_in_scope, DeviceInboxRead};
use super::sync::{
    account_pts_page_size, account_state_page_size, has_sync_baseline_in_scope,
    read_account_pts_in_scope, read_account_state_in_scope, with_envelope_scope,
    AccountPtsDifference, AccountStateDifference,
};
use super::EnvelopeStorageError;
use crate::protocol::auth_scope::AuthSessionScope;
use crate::updates::{config::UpdatesConfig, types::UpdatePartitionKey};

/// Independent page limits for the v2 difference queues.
#[derive(Clone, Copy, Debug, Default)]
pub struct EnvelopeDifferenceLimits {
    pub pts: Option<i32>,
    pub seq: Option<i32>,
    pub qts: Option<i32>,
}

impl EnvelopeDifferenceLimits {
    /// Checks the cursor and page parameters before acquiring a connection or entering storage.
    pub(crate) fn validate(self, from: &SyncState) -> Result<(), &'static str> {
        if [from.pts, from.seq, from.qts, from.date]
            .into_iter()
            .any(|position| position < 0)
        {
            return Err("PERSISTENT_TIMESTAMP_INVALID");
        }
        if [self.pts, self.seq, self.qts]
            .into_iter()
            .flatten()
            .any(|limit| limit < 0)
        {
            return Err("LIMIT_INVALID");
        }
        Ok(())
    }
}

/// A synchronization queue identified in a difference outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnvelopeQueue {
    Pts,
    Seq,
    Qts,
}

/// Full-width positions covered by a difference read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EnvelopePositions {
    pub pts: i64,
    pub seq: i64,
    pub qts: i64,
}

/// A v2 difference page or the outcome requiring the client to recover its position.
#[derive(Debug, PartialEq)]
pub enum EnvelopeDifferenceRead {
    BaselineRequired,
    Ahead {
        queue: EnvelopeQueue,
        client: i64,
        server: i64,
    },
    TooLong {
        positions: EnvelopePositions,
        queue: EnvelopeQueue,
    },
    Page {
        positions: EnvelopePositions,
        pts_updates: Vec<UkUpdate>,
        state_entries: Vec<StateEntry>,
        inbox_entries: Vec<QtsEntry>,
        has_more: bool,
    },
}

/// Reads all v2 difference queues against one authorized PostgreSQL snapshot.
pub fn read_envelope_difference(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    from: &SyncState,
    limits: EnvelopeDifferenceLimits,
    config: &UpdatesConfig,
) -> Result<EnvelopeDifferenceRead, EnvelopeStorageError> {
    limits
        .validate(from)
        .map_err(|reason| EnvelopeStorageError::Validation(reason.into()))?;
    let pts_limit = account_pts_page_size(limits.pts, config)?;
    let seq_limit = account_state_page_size(limits.seq)?;
    let qts_limit = inbox_page_size(limits.qts.unwrap_or(0))?;
    tracing::debug!(
        app_id = scope.app_id,
        pts = from.pts,
        seq = from.seq,
        qts = from.qts,
        pts_limit,
        seq_limit,
        qts_limit,
        "reading IM envelope difference"
    );

    conn.build_transaction()
        .read_only()
        .repeatable_read()
        .run(|conn| {
            with_envelope_scope(conn, scope, |tx| {
                if !has_sync_baseline_in_scope(tx, scope)? {
                    return Ok(EnvelopeDifferenceRead::BaselineRequired);
                }
                let heads = read_difference_heads(tx, scope)?;
                let queues = [
                    (EnvelopeQueue::Pts, from.pts, heads.pts),
                    (EnvelopeQueue::Seq, from.seq, heads.seq),
                    (EnvelopeQueue::Qts, from.qts, heads.last_qts),
                ];
                if let Some((queue, client, server)) = queues
                    .into_iter()
                    .find(|(_, client, server)| client > server)
                {
                    tracing::debug!(
                        app_id = scope.app_id,
                        ?queue,
                        client,
                        server,
                        "IM position ahead"
                    );
                    return Ok(EnvelopeDifferenceRead::Ahead {
                        queue,
                        client,
                        server,
                    });
                }

                let recover = |queue| {
                    tracing::debug!(
                        app_id = scope.app_id,
                        ?queue,
                        "IM difference needs a snapshot"
                    );
                    EnvelopeDifferenceRead::TooLong {
                        positions: EnvelopePositions {
                            pts: heads.pts,
                            seq: heads.seq,
                            qts: heads.acked_qts,
                        },
                        queue,
                    }
                };
                if from.seq < heads.seq_floor {
                    return Ok(recover(EnvelopeQueue::Seq));
                }
                let AccountPtsDifference::Page {
                    updates: pts_updates,
                    covered_pts,
                    has_more: more_pts,
                    ..
                } = read_account_pts_in_scope(tx, scope, from.pts, pts_limit, config)?
                else {
                    return Ok(recover(EnvelopeQueue::Pts));
                };
                let AccountStateDifference::Page {
                    entries: state_entries,
                    covered_seq,
                    has_more: more_seq,
                    ..
                } = read_account_state_in_scope(tx, scope, from.seq, seq_limit)?
                else {
                    return Ok(recover(EnvelopeQueue::Seq));
                };
                let inbox = match read_device_inbox_in_scope(tx, scope, from.qts, qts_limit)? {
                    DeviceInboxRead::Page(page) => page,
                    DeviceInboxRead::Ahead { client, server } => {
                        return Ok(EnvelopeDifferenceRead::Ahead {
                            queue: EnvelopeQueue::Qts,
                            client,
                            server,
                        });
                    }
                };
                Ok(EnvelopeDifferenceRead::Page {
                    positions: EnvelopePositions {
                        pts: covered_pts,
                        seq: covered_seq,
                        qts: inbox.covered_qts,
                    },
                    pts_updates,
                    state_entries,
                    inbox_entries: inbox.entries,
                    has_more: more_pts || more_seq || inbox.has_more,
                })
            })
        })
}

#[derive(QueryableByName)]
struct DifferenceHeads {
    #[diesel(sql_type = BigInt)]
    pts: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = BigInt)]
    seq_floor: i64,
    #[diesel(sql_type = BigInt)]
    last_qts: i64,
    #[diesel(sql_type = BigInt)]
    acked_qts: i64,
}

/// Reads the request-validation and recovery bounds from the already scoped snapshot.
fn read_difference_heads(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<DifferenceHeads, EnvelopeStorageError> {
    let partition_key = UpdatePartitionKey::User {
        app_id: scope.app_id,
        user_id: scope.user_id,
    }
    .to_db_key();
    let heads = diesel::sql_query(
        "SELECT coalesce((
             SELECT counter_value FROM ab_im.pts_counters WHERE partition_key = $5
         ), 0) AS pts, coalesce(s.seq, 0) AS seq, coalesce(s.seq_floor, 0) AS seq_floor,
         coalesce(q.last_qts, 0) AS last_qts, coalesce(q.acked_qts, 0) AS acked_qts
         FROM (VALUES (1)) AS anchor(n)
         LEFT JOIN ab_im.im_state_counters s
           ON s.tenant_id = $1 AND s.app_id = $2 AND s.user_id = $3
         LEFT JOIN ab_im.im_device_qts q
           ON q.tenant_id = $1 AND q.app_id = $2 AND q.user_id = $3 AND q.device_id = $4",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(scope.device_id)
    .bind::<Text, _>(partition_key)
    .get_result(tx)?;
    Ok(heads)
}
