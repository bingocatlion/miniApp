//! Forwards committed auth job receipts to the deployment's Redis channel.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use diesel::{
    connection::SimpleConnection,
    sql_types::{Array, BigInt, Text},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_infra::cache::CacheClient;
use mp_observability::types::Secret;
use serde::Serialize;

use super::IM_REVOCATION_CHANNEL;
use crate::{
    repository::{diesel_impl::revocation::RevokedCredentialDigests, RepositoryError},
    services::credential_hint_cache::{delete_hints, CredentialHintKind},
};

const PG_CHANNEL: &str = "mp_oauth_revocation_done";
const REDIS_CHANNEL: &str = "mp:revocation";
const MAX_RECEIPTS: usize = 1_000;
const DELIVERY_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(QueryableByName, Serialize)]
pub(super) struct Receipt {
    #[diesel(sql_type = BigInt)]
    job_id: i64,
    #[diesel(sql_type = Text)]
    reason: String,
}

/// Holds a dedicated LISTEN session outside the service's reusable transaction pool.
pub(super) struct RevocationNotifications {
    database_url: Secret<String>,
    listener: Mutex<Option<PgConnection>>,
    cache: CacheClient,
}

impl RevocationNotifications {
    /// Binds a PostgreSQL source and a namespaced Redis destination.
    pub(super) fn new(database_url: String, cache: CacheClient) -> Self {
        Self {
            database_url: database_url.into(),
            listener: Mutex::new(None),
            cache,
        }
    }

    /// Polls before the credential batch so the listener sees any completion it commits.
    pub(super) async fn collect_pending(self: &Arc<Self>) -> Vec<Receipt> {
        let notifier = self.clone();
        let poll = tokio::task::spawn_blocking(move || notifier.poll());
        match tokio::time::timeout(DELIVERY_TIMEOUT, poll).await {
            Ok(Ok(Ok(receipts))) => receipts,
            _ => {
                tracing::debug!("OAuth revocation notification poll unavailable");
                Vec::new()
            }
        }
    }

    /// Evicts the affected cache keys after the fenced transaction commits.
    pub(super) async fn evict_hints(&self, revoked: &RevokedCredentialDigests) {
        tokio::join!(
            self.evict_kind(CredentialHintKind::ManifestToken, &revoked.manifests),
            self.evict_kind(CredentialHintKind::DeviceSession, &revoked.device_sessions),
            self.evict_kind(CredentialHintKind::AccessToken, &revoked.access_tokens),
        );
    }

    /// Deletes committed hints with a deadline, leaving PostgreSQL authoritative.
    async fn evict_kind(&self, kind: CredentialHintKind, digests: &[[u8; 32]]) {
        if digests.is_empty() {
            return;
        }
        let deleted = matches!(
            tokio::time::timeout(DELIVERY_TIMEOUT, delete_hints(&self.cache, kind, digests)).await,
            Ok(Ok(()))
        );
        tracing::debug!(
            kind = kind.name(),
            count = digests.len(),
            deleted,
            "OAuth revocation cache eviction processed"
        );
    }

    /// Forwards collected completions after the worker has passed its database fence.
    pub(super) async fn forward(&self, receipts: Vec<Receipt>) {
        if receipts.is_empty() {
            return;
        }
        let count = receipts.len();
        let delivered = matches!(
            tokio::time::timeout(DELIVERY_TIMEOUT, self.publish(receipts)).await,
            Ok(Ok(()))
        );
        tracing::debug!(count, delivered, "OAuth revocation notifications processed");
    }

    /// Reconnects after a broken LISTEN session and reads only authoritative done rows.
    fn poll(&self) -> Result<Vec<Receipt>, RepositoryError> {
        let Ok(mut listener) = self.listener.try_lock() else {
            return Ok(Vec::new());
        };
        let mut connection = match listener.take() {
            Some(connection) => connection,
            None => {
                let mut connection = PgConnection::establish(self.database_url.expose())
                    .map_err(|_| RepositoryError::Connection("revocation listener".into()))?;
                connection
                    .batch_execute("SET ROLE mp_auth_worker; LISTEN mp_oauth_revocation_done")?;
                connection
            }
        };
        // Complete a round trip so libpq receives pending notifications before polling.
        connection.batch_execute("SELECT 1")?;
        let receipts = read_committed_receipts(&mut connection)?;
        *listener = Some(connection);
        Ok(receipts)
    }

    /// Sends only the public notification fields, keeping the job scope in PostgreSQL.
    async fn publish(&self, receipts: Vec<Receipt>) -> Result<(), ()> {
        let mut connection = self.cache.connect().await.map_err(|_| ())?;
        let mut failed = false;
        for receipt in receipts {
            let payload = serde_json::to_vec(&receipt).map_err(|_| ())?;
            for channel in [REDIS_CHANNEL, IM_REVOCATION_CHANNEL] {
                failed |= connection.publish(channel, &payload).await.is_err();
            }
        }
        if failed {
            Err(())
        } else {
            Ok(())
        }
    }
}

/// Resolves notified IDs through the committed queue and ignores unsupported payloads.
fn read_committed_receipts(conn: &mut PgConnection) -> Result<Vec<Receipt>, RepositoryError> {
    let mut job_ids = Vec::new();
    for event in conn.notifications_iter().take(MAX_RECEIPTS) {
        let event = event?;
        if event.channel != PG_CHANNEL {
            continue;
        }
        if let Ok(id) = event.payload.parse::<i64>() {
            job_ids.push(id);
        }
    }
    if job_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(diesel::sql_query(
        "SELECT id AS job_id, reason FROM mp_auth.revocation_job
         WHERE id = ANY($1) AND state = 'done'
           AND reason IN ('consent_revoked', 'user_banned', 'user_deleted', 'device_revoked', 'host_session_revoked',
                          'tenant_suspended', 'host_app_suspended')
         ORDER BY id /* system */",
    )
    .bind::<Array<BigInt>, _>(&job_ids)
    .load(conn)?)
}
