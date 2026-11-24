//! Durable at-least-once outbox relay (f2 task 11.2).

use crate::repository::RepositoryError;
use crate::worker::{Worker, WorkerCtx, WorkerError};
use async_trait::async_trait;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use diesel::pg::PgConnection;
use diesel::sql_types::{BigInt, Integer, Jsonb, Nullable, Text, Timestamptz, Uuid as SqlUuid};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use std::sync::Arc;
use std::time::Duration;

/// A normalized item read from one concrete outbox table.
#[derive(Clone)]
pub struct OutboxRecord {
    pub domain: &'static str,
    pub id: i64,
    pub created_at: DateTime<Utc>,
    pub tenant_id: Option<uuid::Uuid>,
    pub kind: String,
    pub payload: serde_json::Value,
    pub attempts: u32,
}

/// A delivery adapter for one normalized outbox record.
#[async_trait]
pub trait OutboxSink: Send + Sync {
    /// Delivers one item; errors cause a durable retry schedule.
    async fn deliver(&self, record: OutboxRecord) -> Result<(), String>;
}

/// Pending rows and their oldest creation time, including rows in retry backoff.
#[derive(QueryableByName)]
pub struct OutboxBacklog {
    #[diesel(sql_type = BigInt)]
    pub pending: i64,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    pub oldest: Option<DateTime<Utc>>,
}

/// Database operations for a normalized domain outbox source.
pub trait OutboxSource: Send + Sync {
    /// Low-cardinality metric domain for this source.
    fn metric_domain(&self) -> &'static str;

    /// Database role domain for worker transactions.
    fn worker_domain(&self) -> &'static str;

    /// Stable worker lease name.
    fn worker_name(&self) -> &'static str;

    /// Loads due rows in ascending due order.
    fn fetch_due(
        &self,
        connection: &mut PgConnection,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<OutboxRecord>, RepositoryError>;

    /// Marks a delivered row complete.
    fn mark_delivered(
        &self,
        connection: &mut PgConnection,
        record: &OutboxRecord,
        now: DateTime<Utc>,
    ) -> Result<(), RepositoryError>;

    /// Increments attempts and persists the next retry time.
    fn schedule_retry(
        &self,
        connection: &mut PgConnection,
        record: &OutboxRecord,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError>;

    /// Counts all pending rows, including rows waiting for their retry time.
    fn pending_count(&self, connection: &mut PgConnection) -> Result<i64, RepositoryError> {
        Ok(self.backlog(connection)?.pending)
    }

    /// Measures depth and age together so each scrape can use one consistent snapshot.
    fn backlog(&self, connection: &mut PgConnection) -> Result<OutboxBacklog, RepositoryError>;
}

/// Concrete PostgreSQL source configuration for one outbox domain.
#[derive(Debug, Clone, Copy)]
enum SourceDomain {
    Search,
    Analytics,
    Webhook,
    Mail,
}

impl SourceDomain {
    fn label(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Analytics => "analytics",
            Self::Webhook => "notify",
            Self::Mail => "mail",
        }
    }

    fn worker_domain(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Analytics => "analytics",
            Self::Webhook | Self::Mail => "notify",
        }
    }

    fn worker_name(self) -> &'static str {
        match self {
            Self::Search => "outbox_relay_search",
            Self::Analytics => "outbox_relay_analytics",
            Self::Webhook => "outbox_relay_webhook",
            Self::Mail => "outbox_relay_mail",
        }
    }
}

#[derive(Clone, Copy)]
pub struct PostgresOutboxSource {
    source: SourceDomain,
}

#[derive(QueryableByName)]
struct OutboxRow {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    tenant_id: Option<uuid::Uuid>,
    #[diesel(sql_type = Integer)]
    attempts: i32,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Jsonb)]
    payload: serde_json::Value,
}

impl PostgresOutboxSource {
    /// Selects the search projection outbox.
    pub fn search() -> Self {
        Self {
            source: SourceDomain::Search,
        }
    }

    /// Selects the analytics outbox.
    pub fn analytics() -> Self {
        Self {
            source: SourceDomain::Analytics,
        }
    }

    /// Selects the webhook delivery outbox.
    pub fn webhook() -> Self {
        Self {
            source: SourceDomain::Webhook,
        }
    }

    /// Selects the mail queue outbox.
    pub fn mail() -> Self {
        Self {
            source: SourceDomain::Mail,
        }
    }
}

impl OutboxSource for PostgresOutboxSource {
    fn metric_domain(&self) -> &'static str {
        self.source.label()
    }

    fn worker_domain(&self) -> &'static str {
        self.source.worker_domain()
    }

    fn worker_name(&self) -> &'static str {
        self.source.worker_name()
    }

    fn fetch_due(
        &self,
        connection: &mut PgConnection,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<OutboxRecord>, RepositoryError> {
        let query = match self.source {
            SourceDomain::Search => "SELECT id, created_at, tenant_id, attempts, op AS kind, jsonb_build_object('index', index, 'doc_id', doc_id, 'op', op, 'generation', generation, 'payload', payload) AS payload FROM mp_search.search_outbox WHERE processed_at IS NULL AND next_attempt_at <= $1 ORDER BY next_attempt_at, id LIMIT $2",
            SourceDomain::Analytics => "SELECT id, created_at, tenant_id, attempts, event AS kind, jsonb_build_object('event', event, 'ts', ts, 'payload', payload, 'dedup_key', dedup_key) AS payload FROM mp_analytics.analytics_outbox WHERE flushed_at IS NULL AND next_attempt_at <= $1 ORDER BY next_attempt_at, id LIMIT $2",
            SourceDomain::Webhook => "SELECT id, created_at, tenant_id, attempts, event AS kind, jsonb_build_object('client_id', client_id, 'event', event, 'event_id', event_id, 'payload', payload) AS payload FROM mp_notify.webhook_delivery WHERE state = 'pending' AND next_attempt_at <= $1 ORDER BY next_attempt_at, id LIMIT $2",
            SourceDomain::Mail => "SELECT id, created_at, tenant_id, attempts, template AS kind, jsonb_build_object('to_addr', to_addr, 'template', template, 'locale', locale, 'params', params) AS payload FROM mp_notify.mail_queue WHERE state = 'pending' AND next_attempt_at <= $1 ORDER BY next_attempt_at, id LIMIT $2",
        };
        let rows = sql_query(query)
            .bind::<Timestamptz, _>(now)
            .bind::<BigInt, _>(limit as i64)
            .load::<OutboxRow>(connection)?;
        Ok(rows
            .into_iter()
            .map(|row| OutboxRecord {
                domain: self.metric_domain(),
                id: row.id,
                created_at: row.created_at,
                tenant_id: row.tenant_id,
                kind: row.kind,
                payload: row.payload,
                attempts: row.attempts.max(0) as u32,
            })
            .collect())
    }

    fn mark_delivered(
        &self,
        connection: &mut PgConnection,
        record: &OutboxRecord,
        now: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        let query = match self.source {
            SourceDomain::Search => "UPDATE mp_search.search_outbox SET processed_at = $3 WHERE id = $1 AND created_at = $2 AND processed_at IS NULL",
            SourceDomain::Analytics => "UPDATE mp_analytics.analytics_outbox SET flushed_at = $3 WHERE id = $1 AND created_at = $2 AND flushed_at IS NULL",
            SourceDomain::Webhook => "UPDATE mp_notify.webhook_delivery SET state = 'delivered' WHERE id = $1 AND created_at = $2 AND state = 'pending'",
            SourceDomain::Mail => "UPDATE mp_notify.mail_queue SET state = 'sent', updated_at = $3 WHERE id = $1 AND created_at = $2 AND state = 'pending'",
        };
        match self.source {
            SourceDomain::Webhook => {
                sql_query(query)
                    .bind::<BigInt, _>(record.id)
                    .bind::<Timestamptz, _>(record.created_at)
                    .execute(connection)?;
            }
            _ => {
                sql_query(query)
                    .bind::<BigInt, _>(record.id)
                    .bind::<Timestamptz, _>(record.created_at)
                    .bind::<Timestamptz, _>(now)
                    .execute(connection)?;
            }
        }
        Ok(())
    }

    fn schedule_retry(
        &self,
        connection: &mut PgConnection,
        record: &OutboxRecord,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        let query = match self.source {
            SourceDomain::Search => "UPDATE mp_search.search_outbox SET attempts = attempts + 1, next_attempt_at = $3 WHERE id = $1 AND created_at = $2 AND processed_at IS NULL",
            SourceDomain::Analytics => "UPDATE mp_analytics.analytics_outbox SET attempts = attempts + 1, next_attempt_at = $3 WHERE id = $1 AND created_at = $2 AND flushed_at IS NULL",
            SourceDomain::Webhook => "UPDATE mp_notify.webhook_delivery SET attempts = attempts + 1, next_attempt_at = $3 WHERE id = $1 AND created_at = $2 AND state = 'pending'",
            SourceDomain::Mail => "UPDATE mp_notify.mail_queue SET attempts = attempts + 1, next_attempt_at = $3 WHERE id = $1 AND created_at = $2 AND state = 'pending'",
        };
        sql_query(query)
            .bind::<BigInt, _>(record.id)
            .bind::<Timestamptz, _>(record.created_at)
            .bind::<Timestamptz, _>(next_attempt_at)
            .execute(connection)?;
        Ok(())
    }

    fn backlog(&self, connection: &mut PgConnection) -> Result<OutboxBacklog, RepositoryError> {
        let query = match self.source {
            SourceDomain::Search => "SELECT COUNT(*) AS pending, MIN(created_at) AS oldest FROM mp_search.search_outbox WHERE processed_at IS NULL",
            SourceDomain::Analytics => "SELECT COUNT(*) AS pending, MIN(created_at) AS oldest FROM mp_analytics.analytics_outbox WHERE flushed_at IS NULL",
            SourceDomain::Webhook => "SELECT COUNT(*) AS pending, MIN(created_at) AS oldest FROM mp_notify.webhook_delivery WHERE state = 'pending'",
            SourceDomain::Mail => "SELECT COUNT(*) AS pending, MIN(created_at) AS oldest FROM mp_notify.mail_queue WHERE state = 'pending'",
        };
        Ok(sql_query(query).get_result::<OutboxBacklog>(connection)?)
    }
}

/// One domain-specific relay worker.
pub struct OutboxRelayWorker {
    source: Arc<dyn OutboxSource>,
    sink: Arc<dyn OutboxSink>,
    clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}

impl OutboxRelayWorker {
    /// Creates a relay using the system clock.
    pub fn new(source: Arc<dyn OutboxSource>, sink: Arc<dyn OutboxSink>) -> Self {
        Self {
            source,
            sink,
            clock: Arc::new(Utc::now),
        }
    }

    /// Replaces the clock for deterministic retry tests.
    pub fn with_clock<F>(mut self, clock: F) -> Self
    where
        F: Fn() -> DateTime<Utc> + Send + Sync + 'static,
    {
        self.clock = Arc::new(clock);
        self
    }
}

#[async_trait]
impl Worker for OutboxRelayWorker {
    fn name(&self) -> &'static str {
        self.source.worker_name()
    }
    fn domain(&self) -> &'static str {
        self.source.worker_domain()
    }
    fn interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let source = Arc::clone(&self.source);
        let now = (self.clock)();
        let limit = self.batch_limit();
        let records = ctx
            .tx_blocking(move |connection| source.fetch_due(connection, now, limit))
            .await?;

        for record in &records {
            if let Err(_error) = self.sink.deliver(record.clone()).await {
                let next_attempt_at = (self.clock)()
                    + ChronoDuration::from_std(retry_delay(record.attempts.saturating_add(1)))
                        .unwrap_or_else(|_| ChronoDuration::seconds(30));
                tracing::warn!(
                    domain = record.domain,
                    id = record.id,
                    attempt = record.attempts.saturating_add(1),
                    "outbox delivery failed; retry scheduled"
                );
                let source = Arc::clone(&self.source);
                let record = record.clone();
                ctx.tx_blocking(move |connection| {
                    source.schedule_retry(connection, &record, next_attempt_at)
                })
                .await?;
            } else {
                let source = Arc::clone(&self.source);
                let record = record.clone();
                let delivered_at = (self.clock)();
                ctx.tx_blocking(move |connection| {
                    source.mark_delivered(connection, &record, delivered_at)
                })
                .await?;
            }
        }

        let source = Arc::clone(&self.source);
        let backlog = ctx
            .tx_blocking(move |connection| source.backlog(connection))
            .await?;
        let observed_at = (self.clock)();
        let lag = backlog
            .oldest
            .map_or(0, |oldest| (observed_at - oldest).num_seconds().max(0));
        crate::worker::metrics::record_outbox_backlog(
            self.source.metric_domain(),
            backlog.pending,
            lag,
        );
        tracing::debug!(
            domain = self.source.metric_domain(),
            fetched = records.len(),
            pending = backlog.pending,
            lag,
            "outbox relay tick complete"
        );
        Ok(records.len())
    }
}

/// Returns the exponential retry delay for a one-based failed attempt.
pub fn retry_delay(attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1).min(5);
    let seconds = 1_u64.checked_shl(exponent).unwrap_or(30).min(30);
    Duration::from_secs(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Retry delay doubles from one second and caps at thirty seconds.
    #[test]
    fn should_double_retry_delay_and_cap_at_thirty_seconds() {
        // given
        let attempts = [1, 2, 3, 4, 5, 6, 7];
        let expected_seconds = [1, 2, 4, 8, 16, 30, 30];

        // when / then
        for (attempt, expected) in attempts.into_iter().zip(expected_seconds) {
            assert_eq!(retry_delay(attempt), Duration::from_secs(expected));
        }
    }
}
