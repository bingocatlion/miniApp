use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroU16,
};

use chrono::{DateTime, Datelike, Utc};
use duckdb::{params, Connection};
use uuid::Uuid;

use super::DuckDbAnalyticsStore;
use crate::analytics::{events::MAX_OUTBOX_BATCH, AnalyticsError};

const MILLIS_PER_DAY: i64 = 86_400_000;
const CHECKPOINT_INTERVAL_DAYS: i64 = 7;
const TENANT_IDS: &str = "SELECT unnest(string_split(?, ','))::UUID";

/// The last successful purge for a tenant and its oldest admissible event timestamp.
pub(super) struct RetentionProgress {
    pub(super) cutoff_ms: i64,
    last_run_day: i32,
}

/// Reads the maintenance state of a bounded list of canonical tenant UUID strings.
pub(super) fn load_progress(
    connection: &Connection,
    tenants: &str,
) -> duckdb::Result<HashMap<String, RetentionProgress>> {
    let sql = format!(
        "SELECT tenant_id::VARCHAR, cutoff_ms, last_run_day
                       FROM _tenant_retention WHERE tenant_id IN ({TENANT_IDS})"
    );
    connection
        .prepare(&sql)?
        .query_map([tenants], |row| {
            Ok((
                row.get(0)?,
                RetentionProgress {
                    cutoff_ms: row.get(1)?,
                    last_run_day: row.get(2)?,
                },
            ))
        })?
        .collect()
}

/// Work completed during one DuckDB maintenance call.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DuckDbMaintenance {
    pub tenants_processed: usize,
    pub events_deleted: usize,
    pub checkpointed: bool,
}

impl DuckDbAnalyticsStore {
    /// Applies due tenant retention policies and checkpoints the file when due.
    pub fn maintain_retention(
        &self,
        now: DateTime<Utc>,
        plans: &BTreeMap<Uuid, NonZeroU16>,
    ) -> Result<DuckDbMaintenance, AnalyticsError> {
        let mut database = self
            .database
            .lock()
            .map_err(|_| AnalyticsError::Write("DuckDB analytics writer lock poisoned".into()))?;
        let day = now.date_naive().num_days_from_ce();
        tracing::debug!(
            tenant_count = plans.len(),
            day,
            "maintain DuckDB analytics retention"
        );
        let mut completed = apply_purge(&mut database, plans, day, now.timestamp_millis())
            .map_err(|_| {
                AnalyticsError::Write("DuckDB analytics retention transaction failed".into())
            })?;

        let last_checkpoint: Option<i32> = database
            .query_row(
                "SELECT (SELECT v::INTEGER FROM _meta WHERE k = 'last_checkpoint_day')",
                [],
                |row| row.get(0),
            )
            .map_err(|_| AnalyticsError::Write("read DuckDB checkpoint date".into()))?;
        if last_checkpoint
            .is_none_or(|last| i64::from(day) - i64::from(last) >= CHECKPOINT_INTERVAL_DAYS)
        {
            // A concurrent read can cause CHECKPOINT to fail. Only record success after it finishes.
            database
                .execute_batch("CHECKPOINT")
                .map_err(|_| AnalyticsError::Write("DuckDB analytics checkpoint failed".into()))?;
            database.execute(
                "INSERT INTO _meta VALUES ('last_checkpoint_day', ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                [day.to_string()],
            ).map_err(|_| AnalyticsError::Write("record DuckDB checkpoint date".into()))?;
            completed.checkpointed = true;
        }
        tracing::debug!(
            tenants_processed = completed.tenants_processed,
            events_deleted = completed.events_deleted,
            checkpointed = completed.checkpointed,
            "maintained DuckDB analytics retention"
        );
        Ok(completed)
    }
}

/// Applies all due tenant policies and commits their deletion bounds with the removals.
fn apply_purge(
    database: &mut Connection,
    plans: &BTreeMap<Uuid, NonZeroU16>,
    day: i32,
    now_ms: i64,
) -> duckdb::Result<DuckDbMaintenance> {
    let mut completed = DuckDbMaintenance::default();
    if plans.is_empty() {
        return Ok(completed);
    }
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (tenant, days) in plans {
        groups.entry(*days).or_default().push(tenant.to_string());
    }

    let update = format!(
        "INSERT INTO _tenant_retention
        SELECT tenant_id, ?, ? FROM ({TENANT_IDS}) AS planned(tenant_id)
        ON CONFLICT (tenant_id) DO UPDATE SET
            cutoff_ms = greatest(_tenant_retention.cutoff_ms, excluded.cutoff_ms),
            last_run_day = excluded.last_run_day"
    );
    let delete = format!(
        "DELETE FROM events USING _tenant_retention
        WHERE events.tenant_id = _tenant_retention.tenant_id
          AND events.ts < make_timestamp_ms(_tenant_retention.cutoff_ms)
          AND _tenant_retention.tenant_id IN ({TENANT_IDS})"
    );
    let tx = database.transaction()?;
    for (days, tenants) in groups {
        let cutoff_ms = now_ms - i64::from(days.get()) * MILLIS_PER_DAY;
        for chunk in tenants.chunks(MAX_OUTBOX_BATCH) {
            let progress = load_progress(&tx, &chunk.join(","))?;
            let due: Vec<_> = chunk
                .iter()
                .filter(|id| {
                    progress
                        .get(*id)
                        .is_none_or(|state| state.last_run_day < day)
                })
                .map(String::as_str)
                .collect();
            if due.is_empty() {
                continue;
            }
            let due_ids = due.join(",");
            tx.execute(&update, params![cutoff_ms, day, due_ids])?;
            completed.events_deleted += tx.execute(&delete, [due_ids])?;
            completed.tenants_processed += due.len();
        }
    }
    tx.commit()?;
    Ok(completed)
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;
    use crate::analytics::{AnalyticsOutboxEvent, MiniAppAnalyticsKind};

    /// Lists the physical row IDs to detect deleted rows being restored by a replay.
    fn retained_ids(store: &DuckDbAnalyticsStore) -> Vec<i64> {
        store
            .read(|connection| {
                connection
                    .prepare("SELECT outbox_id FROM events ORDER BY outbox_id")?
                    .query_map([], |row| row.get(0))?
                    .collect::<duckdb::Result<_>>()
            })
            .unwrap()
    }

    /// Uses different tenant plans and retries across reopen, shortened and lengthened retention.
    #[test]
    fn retention_and_checkpoint_keep_the_boundary_and_do_not_restore_expired_rows() {
        let dir = tempfile::tempdir().unwrap();
        let store = DuckDbAnalyticsStore::open(dir.path()).unwrap();
        let short = Uuid::from_u128(1);
        let long = Uuid::from_u128(2);
        let unnamed = Uuid::from_u128(3);
        let now = "2026-11-24T12:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let edge = now - TimeDelta::days(7);
        let old = now - TimeDelta::days(8);
        let row = |outbox_id, tenant_id, timestamp| AnalyticsOutboxEvent {
            outbox_id,
            tenant_id,
            timestamp,
            host_app_id: Uuid::from_u128(42),
            app_id: Uuid::from_u128(43),
            version_code: 1,
            device_hash: [1; 32],
            retention_days: 7.try_into().unwrap(),
            kind: MiniAppAnalyticsKind::Launch { scene: None },
        };
        let events = [
            row(1, short, old),
            row(2, short, edge),
            row(3, short, edge - TimeDelta::milliseconds(1)),
            row(4, long, old),
            row(5, unnamed, old),
        ];
        store.write_batch_idempotent(&events).unwrap();
        let plans = BTreeMap::from([
            (short, 7.try_into().unwrap()),
            (long, 30.try_into().unwrap()),
        ]);
        assert_eq!(
            store.maintain_retention(now, &plans).unwrap(),
            DuckDbMaintenance {
                tenants_processed: 2,
                events_deleted: 2,
                checkpointed: true
            }
        );
        assert_eq!(retained_ids(&store), [2, 4, 5]);
        assert_eq!(
            store
                .maintain_retention(now + TimeDelta::hours(1), &plans)
                .unwrap(),
            DuckDbMaintenance::default()
        );
        let extra = BTreeMap::from([(unnamed, 7.try_into().unwrap())]);
        assert_eq!(
            store.maintain_retention(now, &extra).unwrap(),
            DuckDbMaintenance {
                tenants_processed: 1,
                events_deleted: 1,
                checkpointed: false
            }
        );
        drop(store);

        let store = DuckDbAnalyticsStore::open(dir.path()).unwrap();
        assert_eq!(
            store.maintain_retention(now, &plans).unwrap(),
            DuckDbMaintenance::default()
        );
        store.write_batch_idempotent(&events).unwrap();
        store
            .write_batch_idempotent(&[row(6, short, old), row(7, short, now)])
            .unwrap();
        assert_eq!(retained_ids(&store), [2, 4, 7]);
        let extended = BTreeMap::from([(short, 30.try_into().unwrap())]);
        assert_eq!(
            store
                .maintain_retention(now + TimeDelta::days(1), &extended)
                .unwrap(),
            DuckDbMaintenance {
                tenants_processed: 1,
                events_deleted: 0,
                checkpointed: false
            }
        );
        store.write_batch_idempotent(&[row(8, short, old)]).unwrap();
        assert_eq!(retained_ids(&store), [2, 4, 7]);
        let checkpoint = store
            .maintain_retention(now + TimeDelta::days(7), &BTreeMap::new())
            .unwrap();
        assert_eq!(
            checkpoint,
            DuckDbMaintenance {
                checkpointed: true,
                ..DuckDbMaintenance::default()
            }
        );
    }
}
