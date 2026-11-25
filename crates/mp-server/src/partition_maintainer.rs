//! Whitelisted PostgreSQL partition rolling and retention (f2 task 11.4).

use crate::config::{AnalyticsOutboxConfig, ANALYTICS_OUTBOX_MIN_RETENTION_DAYS};
use crate::worker::{Worker, WorkerCtx, WorkerError};
use async_trait::async_trait;
use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, Utc};
use diesel::sql_types::{BigInt, Bool, Date, Integer, Nullable, Text, Timestamptz};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration as StdDuration;

/// Calendar cadence for a PostgreSQL range partition set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartitionCadence {
    Daily,
    Monthly,
}

/// Planned partition starts and the exclusive bound eligible for retention checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionWindow {
    /// Inclusive starts to create.
    pub create_starts: Vec<NaiveDate>,
    /// Exclusive bound before which a whole child may be considered for dropping.
    pub drop_before: Option<NaiveDate>,
}

/// Plans calendar partitions from an injected UTC instant.
pub fn plan_partition_window(
    now: DateTime<Utc>,
    cadence: PartitionCadence,
    create_count: usize,
    retention_days: i64,
) -> PartitionWindow {
    let today = now.date_naive();
    let create_starts = match cadence {
        PartitionCadence::Daily => (0..create_count)
            .map(|offset| today + Duration::days(i64::try_from(offset).unwrap_or(i64::MAX)))
            .collect(),
        PartitionCadence::Monthly => {
            let current_month = today.with_day(1).expect("first day of a valid month");
            (0..create_count)
                .filter_map(|offset| {
                    current_month.checked_add_months(Months::new(u32::try_from(offset).ok()?))
                })
                .collect()
        }
    };
    let drop_before = (retention_days > 0).then(|| today - Duration::days(retention_days));
    PartitionWindow {
        create_starts,
        drop_before,
    }
}

pub use crate::worker::{Clock, SystemClock};

/// A partition identity and its half-open calendar range.
#[derive(Debug, Clone)]
pub struct PartitionRef {
    /// Child relation name without schema.
    pub partition_name: String,
    /// Schema-qualified child relation name.
    pub qualified_name: String,
    /// Inclusive UTC date of the partition.
    pub start: NaiveDate,
    /// Exclusive UTC date after the partition.
    pub end: NaiveDate,
}

/// Audit archive request for one independent export attempt.
#[derive(Debug, Clone)]
pub struct AuditArchiveRequest {
    /// Partition metadata to export.
    pub partition: PartitionRef,
    /// Unique object key that another export attempt cannot overwrite.
    pub archive_key: String,
}

/// Cursor matching both columns of the audit ledger primary key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct AuditArchiveCursor {
    /// Audit ledger identifier.
    pub id: i64,
    /// UTC timestamp distinguishing rows that share an ID.
    pub created_at: DateTime<Utc>,
}

impl AuditArchiveCursor {
    /// Reads the primary key from the database row's JSON representation.
    pub fn from_row(row: &Value) -> Result<Self, String> {
        let id = row["id"].as_i64().ok_or("invalid audit row id")?;
        let created_at =
            DateTime::<Utc>::deserialize(&row["created_at"]).map_err(|error| error.to_string())?;
        Ok(Self { id, created_at })
    }
}

/// Reads an audit partition in bounded pages for an archive encoder.
#[async_trait]
pub trait AuditPartitionReader: Send + Sync {
    /// Returns at most `limit` rows in primary key order after the exclusive cursor.
    async fn read_page(
        &self,
        partition: &str,
        after: Option<AuditArchiveCursor>,
        limit: i32,
    ) -> Result<Vec<Value>, WorkerError>;
}

/// Encodes and uploads one partition. Implementations must finish the object before returning success.
#[async_trait]
pub trait AuditPartitionArchiver: Send + Sync {
    /// Returns the number of exported rows after durable upload succeeds.
    async fn archive(
        &self,
        request: AuditArchiveRequest,
        reader: Arc<dyn AuditPartitionReader>,
    ) -> Result<u64, String>;
}

/// Bounded page reader that uses a fenced platform-worker transaction and a SECURITY DEFINER SQL function.
pub struct FencedAuditPartitionReader {
    ctx: WorkerCtx,
}

impl FencedAuditPartitionReader {
    /// Binds reads to the active partition worker lease.
    pub fn new(ctx: WorkerCtx) -> Self {
        Self { ctx }
    }
}

#[derive(QueryableByName)]
struct JsonRow {
    #[diesel(sql_type = diesel::sql_types::Jsonb)]
    row: Value,
}

#[async_trait]
impl AuditPartitionReader for FencedAuditPartitionReader {
    async fn read_page(
        &self,
        partition: &str,
        after: Option<AuditArchiveCursor>,
        limit: i32,
    ) -> Result<Vec<Value>, WorkerError> {
        tracing::debug!(target: "partition_maintainer.archive", %partition, ?after, limit, "read audit archive page");
        let partition = partition.to_owned();
        let rows: Vec<Value> = self
            .ctx
            .tx_blocking(move |connection| {
                let rows = sql_query(
                    "SELECT row FROM mp_platform.read_audit_partition_page($1::regclass, $2, $3, $4) AS page(row)",
                )
                .bind::<Text, _>(partition)
                .bind::<Nullable<BigInt>, _>(after.map(|cursor| cursor.id))
                .bind::<Nullable<Timestamptz>, _>(after.map(|cursor| cursor.created_at))
                .bind::<Integer, _>(limit)
                .load::<JsonRow>(connection)?;
                Ok(rows.into_iter().map(|item| item.row).collect())
            })
            .await?;
        tracing::debug!(target: "partition_maintainer.archive", row_count = rows.len(), "audit archive page read");
        Ok(rows)
    }
}

#[derive(Clone, Copy)]
struct ManagedTable {
    parent: &'static str,
    cadence: PartitionCadence,
    create_count: usize,
    retention_days: i64,
    archive_audit: bool,
}

const DAILY_TABLES: [ManagedTable; 2] = [
    ManagedTable {
        parent: "mp_auth.access_token",
        cadence: PartitionCadence::Daily,
        create_count: 7,
        retention_days: 8,
        archive_audit: false,
    },
    ManagedTable {
        parent: "mp_auth.device_session",
        cadence: PartitionCadence::Daily,
        create_count: 7,
        retention_days: 8,
        archive_audit: false,
    },
];

const ANALYTICS_OUTBOX_PARENT: &str = "mp_analytics.analytics_outbox";

const MONTHLY_TABLES: [ManagedTable; 4] = [
    ManagedTable {
        parent: "mp_audit.audit_log",
        cadence: PartitionCadence::Monthly,
        create_count: 4,
        retention_days: 365,
        archive_audit: true,
    },
    ManagedTable {
        parent: ANALYTICS_OUTBOX_PARENT,
        cadence: PartitionCadence::Monthly,
        create_count: 3,
        retention_days: ANALYTICS_OUTBOX_MIN_RETENTION_DAYS as i64,
        archive_audit: false,
    },
    ManagedTable {
        parent: "mp_notify.webhook_delivery",
        cadence: PartitionCadence::Monthly,
        create_count: 3,
        retention_days: 30,
        archive_audit: false,
    },
    ManagedTable {
        // NFR §6 declares release_event permanent: keep creating partitions and never drop them.
        parent: "mp_release.release_event",
        cadence: PartitionCadence::Monthly,
        create_count: 3,
        retention_days: 0,
        archive_audit: false,
    },
];

#[derive(QueryableByName)]
struct PartitionNameRow {
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Text)]
    qualified_name: String,
}

#[derive(QueryableByName)]
struct IntegerRow {
    #[diesel(sql_type = Integer)]
    value: i32,
}

#[derive(QueryableByName)]
struct TextRow {
    #[diesel(sql_type = Text)]
    value: String,
}

#[derive(QueryableByName)]
struct BoolRow {
    #[diesel(sql_type = Bool)]
    value: bool,
}

/// Worker that rolls allow-listed daily/monthly partitions and retains audit data until archived.
pub struct PartitionMaintainer {
    archiver: Arc<dyn AuditPartitionArchiver>,
    clock: Arc<dyn Clock>,
    analytics_retention_days: u16,
}

impl PartitionMaintainer {
    /// Applies the same retention policy as the analytics outbox flusher.
    pub fn with_analytics_outbox_policy(mut self, policy: AnalyticsOutboxConfig) -> Self {
        self.analytics_retention_days = policy.retention_days();
        self
    }

    /// Creates a partition maintainer using the system UTC clock.
    pub fn new(archiver: Arc<dyn AuditPartitionArchiver>) -> Self {
        Self::with_clock(archiver, Arc::new(SystemClock))
    }

    /// Creates a partition maintainer with an injected clock.
    pub fn with_clock(archiver: Arc<dyn AuditPartitionArchiver>, clock: Arc<dyn Clock>) -> Self {
        Self {
            archiver,
            clock,
            analytics_retention_days: ANALYTICS_OUTBOX_MIN_RETENTION_DAYS,
        }
    }

    /// Creates each partition start in a separate fenced DDL transaction.
    async fn create_window(
        &self,
        ctx: &WorkerCtx,
        table: ManagedTable,
        now: DateTime<Utc>,
    ) -> Result<(), WorkerError> {
        let window = plan_partition_window(now, table.cadence, table.create_count, 0);
        for start in window.create_starts {
            let parent = table.parent.to_owned();
            let cadence = match table.cadence {
                PartitionCadence::Daily => "daily",
                PartitionCadence::Monthly => "monthly",
            };
            ctx.tx_blocking(move |connection| {
                let row = sql_query(
                    "SELECT mp_platform.ensure_managed_partition($1::regclass, $2, $3) AS value",
                )
                .bind::<Text, _>(parent)
                .bind::<Date, _>(start)
                .bind::<Text, _>(cadence)
                .get_result::<TextRow>(connection)?;
                tracing::debug!(target: "partition_maintainer", partition = %row.value, "partition ensured");
                Ok(())
            })
            .await?;
        }
        Ok(())
    }

    /// Lists only the child partitions of one configured parent and parses generated names.
    async fn partitions(
        &self,
        ctx: &WorkerCtx,
        table: ManagedTable,
    ) -> Result<Vec<PartitionRef>, WorkerError> {
        let parent = table.parent.to_owned();
        let cadence = table.cadence;
        let rows = ctx
            .tx_blocking(move |connection| {
                let rows = sql_query(
                    "SELECT child.relname AS name, child.oid::regclass::text AS qualified_name \
                     FROM pg_catalog.pg_inherits i \
                     JOIN pg_catalog.pg_class child ON child.oid=i.inhrelid \
                     WHERE i.inhparent=$1::regclass ORDER BY child.relname",
                )
                .bind::<Text, _>(parent)
                .load::<PartitionNameRow>(connection)?;
                Ok(rows)
            })
            .await?;
        Ok(rows
            .into_iter()
            .filter_map(|row| partition_ref(row, cadence))
            .collect())
    }

    /// Reads the maximum configured tenant retention so no tenant loses retained audit rows.
    async fn audit_retention_days(&self, ctx: &WorkerCtx) -> Result<i64, WorkerError> {
        let days = ctx
            .tx_blocking(|connection| {
                let row = sql_query("SELECT mp_platform.audit_retention_days() AS value")
                    .get_result::<IntegerRow>(connection)?;
                Ok(i64::from(row.value))
            })
            .await?;
        Ok(days.max(0))
    }

    /// Checks that every analytics row in the month was flushed beyond its seven-day retention window.
    async fn can_drop_analytics(
        &self,
        ctx: &WorkerCtx,
        partition: &PartitionRef,
        cutoff: DateTime<Utc>,
    ) -> Result<bool, WorkerError> {
        let name = partition.qualified_name.clone();
        let expired = ctx
            .tx_blocking(move |connection| {
                let row = sql_query(
                    "SELECT mp_platform.analytics_partition_is_expired($1::regclass, $2) AS value",
                )
                .bind::<Text, _>(name)
                // The SQL helper accepts equality. Keep the flusher's strict cutoff at
                // PostgreSQL timestamp precision when considering a whole partition.
                .bind::<Timestamptz, _>(cutoff - Duration::microseconds(1))
                .get_result::<BoolRow>(connection)?;
                Ok(row.value)
            })
            .await?;
        Ok(expired)
    }

    /// Drops a non-audit child through the managed DDL allow-list.
    async fn drop_partition(
        &self,
        ctx: &WorkerCtx,
        parent: &'static str,
        partition: &PartitionRef,
    ) -> Result<(), WorkerError> {
        let parent = parent.to_owned();
        let child = partition.qualified_name.clone();
        ctx.tx_blocking(move |connection| {
            sql_query("SELECT mp_platform.drop_managed_partition($1::regclass, $2::regclass)")
                .bind::<Text, _>(parent)
                .bind::<Text, _>(child)
                .execute(connection)?;
            Ok(())
        })
        .await
    }

    /// Uploads the month and atomically validates the row count, records its receipt and drops it.
    async fn archive_and_drop(
        &self,
        ctx: &WorkerCtx,
        partition: PartitionRef,
    ) -> Result<(), WorkerError> {
        // Unique keys keep overlapping attempts safe even if a worker loses its lease during upload.
        let key = format!(
            "archive/audit/{}-{}.parquet",
            partition.name(),
            uuid::Uuid::new_v4().simple()
        );
        let child = partition.qualified_name.clone();
        tracing::debug!(target: "partition_maintainer.archive", partition = %child, archive_key = %key, "archive expired audit partition");
        let reader = Arc::new(FencedAuditPartitionReader::new(ctx.clone()));
        let exported_rows = self
            .archiver
            .archive(
                AuditArchiveRequest {
                    partition,
                    archive_key: key.clone(),
                },
                reader,
            )
            .await
            .map_err(WorkerError::Other)?;
        let exported_rows = i64::try_from(exported_rows)
            .map_err(|_| WorkerError::Other("audit archive count exceeds bigint".into()))?;
        ctx.tx_blocking(move |connection| {
            sql_query("SELECT mp_platform.complete_audit_partition_archive($1::regclass, $2, $3)")
                .bind::<Text, _>(child)
                .bind::<Text, _>(key)
                .bind::<BigInt, _>(exported_rows)
                .execute(connection)?;
            Ok(())
        })
        .await?;
        tracing::info!(target: "partition_maintainer.archive", exported_rows, "audit partition archived");
        Ok(())
    }

    /// Applies retention to eligible children and fails closed when audit export fails.
    async fn maintain_retention(
        &self,
        ctx: &WorkerCtx,
        table: ManagedTable,
        now: DateTime<Utc>,
    ) -> Result<usize, WorkerError> {
        if table.retention_days <= 0 && !table.archive_audit {
            return Ok(0);
        }
        let is_analytics = table.parent == ANALYTICS_OUTBOX_PARENT;
        let retention_days = if table.archive_audit {
            self.audit_retention_days(ctx).await?
        } else if is_analytics {
            i64::from(self.analytics_retention_days)
        } else {
            table.retention_days
        };
        let window = plan_partition_window(now, table.cadence, 0, retention_days);
        let Some(cutoff_date) = window.drop_before else {
            return Ok(0);
        };
        let exact_cutoff = now - Duration::days(retention_days);
        let partitions = self.partitions(ctx, table).await?;
        let mut dropped = 0;
        for partition in partitions {
            if partition.end > cutoff_date {
                continue;
            }
            if is_analytics
                && !self
                    .can_drop_analytics(ctx, &partition, exact_cutoff)
                    .await?
            {
                continue;
            }

            if table.archive_audit {
                let child = partition.qualified_name.clone();
                if let Err(error) = self.archive_and_drop(ctx, partition).await {
                    crate::worker::metrics::inc_audit_archive_failure();
                    tracing::error!(partition = %child, "audit partition archive failed; partition retained");
                    return Err(error);
                }
            } else {
                self.drop_partition(ctx, table.parent, &partition).await?;
            }
            dropped += 1;
        }
        Ok(dropped)
    }
}

impl PartitionRef {
    /// Returns the child table's generated partition suffix.
    pub fn name(&self) -> &str {
        &self.partition_name
    }
}

/// Parses a generated child name into its half-open calendar range.
fn partition_ref(row: PartitionNameRow, cadence: PartitionCadence) -> Option<PartitionRef> {
    let suffix = row.name.rsplit_once("_p")?.1;
    let start = match cadence {
        PartitionCadence::Daily => NaiveDate::parse_from_str(suffix, "%Y%m%d").ok()?,
        PartitionCadence::Monthly => {
            NaiveDate::parse_from_str(&format!("{suffix}01"), "%Y%m%d").ok()?
        }
    };
    let end = match cadence {
        PartitionCadence::Daily => start + Duration::days(1),
        PartitionCadence::Monthly => start.checked_add_months(Months::new(1))?,
    };
    Some(PartitionRef {
        partition_name: row.name,
        qualified_name: row.qualified_name,
        start,
        end,
    })
}

#[async_trait]
impl Worker for PartitionMaintainer {
    fn name(&self) -> &'static str {
        "partition_maintainer"
    }

    fn interval(&self) -> StdDuration {
        StdDuration::from_secs(60 * 60)
    }

    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let now = self.clock.now();
        for table in DAILY_TABLES.into_iter().chain(MONTHLY_TABLES) {
            self.create_window(ctx, table, now).await?;
        }
        let mut dropped = 0;
        for table in DAILY_TABLES.into_iter().chain(MONTHLY_TABLES) {
            dropped += self.maintain_retention(ctx, table, now).await?;
        }
        tracing::debug!(target: "partition_maintainer", created_for = %now, dropped, "partition maintenance tick finished");
        Ok(dropped)
    }
}
