//! Tenant-scoped transactional outbox writes (f2 task 11.1).

#[cfg(feature = "miniapp-sdk-oauth")]
pub mod native_otp;
pub mod relay;
pub mod search;

use crate::repository::{diesel_impl::host_app::RedactedBind, RepositoryError};
use chrono::{DateTime, Utc};
use diesel::pg::PgConnection;
use diesel::sql_types::{BigInt, Jsonb, Nullable, Text, Timestamptz, Uuid as SqlUuid};
use diesel::{sql_query, RunQueryDsl};
use serde_json::Value;
use uuid::Uuid;

/// Search projection intent recorded with the business transaction.
pub struct NewSearchOutbox {
    pub index: String,
    pub doc_id: String,
    pub op: String,
    pub generation: i64,
    pub payload: Option<Value>,
}

/// Analytics event intent recorded with the business transaction.
pub struct NewAnalyticsOutbox {
    pub event: String,
    pub ts: DateTime<Utc>,
    pub payload: Value,
    pub dedup_key: Option<String>,
}

/// Webhook delivery intent recorded with the business transaction.
pub struct NewWebhookOutbox {
    pub client_id: String,
    pub event: String,
    pub event_id: Uuid,
    pub payload: Value,
}

/// Mail delivery intent recorded with the business transaction.
pub struct NewMailOutbox {
    pub to_addr: String,
    pub template: String,
    pub locale: String,
    pub params: Value,
}

/// Capability for outbox writes, available only inside a tenant transaction.
pub struct TenantTxConn<'a> {
    connection: &'a mut PgConnection,
    tenant_id: Uuid,
}

impl TenantTxConn<'_> {
    /// Provides the active transaction connection to a repository implementation.
    pub(crate) fn connection(&mut self) -> &mut PgConnection {
        self.connection
    }

    /// Returns the tenant set by the enclosing transaction, never caller-supplied by a writer.
    pub(crate) fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }
}

impl<'a> TenantTxConn<'a> {
    /// Binds the private transaction capability to the tenant selected by `TenantTx`.
    pub(crate) fn new(connection: &'a mut PgConnection, tenant_id: Uuid) -> Self {
        Self {
            connection,
            tenant_id,
        }
    }
}

/// Writes outbox intents on the caller's tenant transaction connection.
pub trait OutboxWriter {
    /// Writes a search projection intent.
    fn write_search(
        &self,
        tx: &mut TenantTxConn<'_>,
        item: NewSearchOutbox,
    ) -> Result<(), RepositoryError>;

    /// Writes an analytics event intent, treating an existing tenant dedup key as success.
    fn write_analytics(
        &self,
        tx: &mut TenantTxConn<'_>,
        item: NewAnalyticsOutbox,
    ) -> Result<(), RepositoryError>;

    /// Writes a webhook delivery intent.
    fn write_webhook(
        &self,
        tx: &mut TenantTxConn<'_>,
        item: NewWebhookOutbox,
    ) -> Result<(), RepositoryError>;

    /// Writes a mail delivery intent.
    fn write_mail(
        &self,
        tx: &mut TenantTxConn<'_>,
        item: NewMailOutbox,
    ) -> Result<(), RepositoryError>;
}

/// PostgreSQL implementation for the platform search outbox.
pub struct PostgresOutboxWriter;

/// Inserts an intent on the tenant connection, allocating a generation when requested.
fn insert_search_outbox(
    tx: &mut TenantTxConn<'_>,
    index: &str,
    doc_id: &str,
    op: &str,
    generation: Option<i64>,
    payload: Option<Value>,
) -> Result<(), RepositoryError> {
    let tenant_id = tx.tenant_id();
    tracing::debug!(target: "outbox.writer", %tenant_id, %index, %op, "write search outbox intent");
    let inserted = sql_query(
        "INSERT INTO mp_search.search_outbox (tenant_id, index, doc_id, op, generation, payload)
         VALUES ($1, $2, $3, $4, COALESCE($5, nextval('mp_search.generation_seq')), $6)",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<Text, _>(index)
    .bind::<Text, _>(doc_id)
    .bind::<Text, _>(op)
    .bind::<Nullable<BigInt>, _>(generation)
    .bind::<Nullable<Jsonb>, _>(payload)
    .execute(tx.connection())?;
    tracing::debug!(target: "outbox.writer", %tenant_id, inserted, "recorded search outbox intent");
    Ok(())
}

impl OutboxWriter for PostgresOutboxWriter {
    fn write_search(
        &self,
        tx: &mut TenantTxConn<'_>,
        item: NewSearchOutbox,
    ) -> Result<(), RepositoryError> {
        insert_search_outbox(
            tx,
            &item.index,
            &item.doc_id,
            &item.op,
            Some(item.generation),
            item.payload,
        )
    }

    fn write_analytics(
        &self,
        tx: &mut TenantTxConn<'_>,
        item: NewAnalyticsOutbox,
    ) -> Result<(), RepositoryError> {
        tracing::debug!(target: "outbox.writer", tenant_id = %tx.tenant_id(), event = %item.event, "write analytics outbox intent");
        let inserted = sql_query("INSERT INTO mp_analytics.analytics_outbox (tenant_id, event, ts, payload, dedup_key) VALUES ($1, $2, $3, $4, $5)")
            .bind::<SqlUuid, _>(tx.tenant_id())
            .bind::<Text, _>(item.event)
            .bind::<Timestamptz, _>(item.ts)
            .bind::<Jsonb, _>(item.payload)
            .bind::<diesel::sql_types::Nullable<Text>, _>(item.dedup_key)
            .execute(tx.connection())?;
        tracing::debug!(target: "outbox.writer", tenant_id = %tx.tenant_id(), inserted, "recorded analytics outbox intent");
        Ok(())
    }

    fn write_webhook(
        &self,
        tx: &mut TenantTxConn<'_>,
        item: NewWebhookOutbox,
    ) -> Result<(), RepositoryError> {
        tracing::debug!(target: "outbox.writer", tenant_id = %tx.tenant_id(), event = %item.event, "write webhook outbox intent");
        sql_query("INSERT INTO mp_notify.webhook_delivery (tenant_id, client_id, event, event_id, payload) VALUES ($1, $2, $3, $4, $5)")
            .bind::<SqlUuid, _>(tx.tenant_id())
            .bind::<Text, _>(item.client_id)
            .bind::<Text, _>(item.event)
            .bind::<SqlUuid, _>(item.event_id)
            .bind::<Jsonb, _>(item.payload)
            .execute(tx.connection())?;
        Ok(())
    }

    fn write_mail(
        &self,
        tx: &mut TenantTxConn<'_>,
        item: NewMailOutbox,
    ) -> Result<(), RepositoryError> {
        tracing::debug!(target: "outbox.writer", tenant_id = %tx.tenant_id(), template = %item.template, locale = %item.locale, "write mail outbox intent");
        sql_query("INSERT INTO mp_notify.mail_queue (tenant_id, to_addr, template, locale, params) VALUES ($1, $2, $3, $4, $5)")
            .bind::<SqlUuid, _>(tx.tenant_id())
            .bind::<Text, _>(RedactedBind(item.to_addr.as_str()))
            .bind::<Text, _>(item.template)
            .bind::<Text, _>(item.locale)
            .bind::<Jsonb, _>(RedactedBind(&item.params))
            .execute(tx.connection())?;
        Ok(())
    }
}
