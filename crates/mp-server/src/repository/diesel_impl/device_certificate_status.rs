//! Live authority for certificates and the issuance boundary after revocation.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Binary, Bool, Text, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::{device_key::DeviceScope, host_app::RedactedBind, tenant_tx::TenantTx};
use crate::{db::DbPool, repository::RepositoryError};

/// The binding verified from a live device session or a signed certificate.
pub(crate) struct CertificateSubject {
    pub scope: DeviceScope,
    pub device_key_id: Uuid,
    pub user_id: Uuid,
    pub public_key: [u8; 32],
}

/// The database's current decision for a time-bound certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CertificateAuthorityState {
    Active,
    Inactive,
    Superseded,
}

#[derive(QueryableByName)]
struct StatusRow {
    #[diesel(sql_type = Text)]
    status: String,
}

#[derive(QueryableByName)]
struct WalPosition {
    #[diesel(sql_type = Text)]
    lsn: String,
}

#[derive(QueryableByName)]
struct ReplicaReplay {
    #[diesel(sql_type = Bool)]
    current: bool,
}

/// Prefers a standby that has replayed the primary position sampled for this lookup.
pub(crate) fn read_with_replica(
    primary: &DbPool,
    replica: Option<&DbPool>,
    subject: &CertificateSubject,
    not_before: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<CertificateAuthorityState, RepositoryError> {
    let mut primary = primary.get()?;
    if let Some(mut replica) = replica.and_then(DbPool::try_get) {
        let required = diesel::sql_query("SELECT pg_current_wal_insert_lsn()::text AS lsn")
            .get_result::<WalPosition>(&mut primary)?;
        if let Ok(Some(state)) =
            read_current_replica(&mut replica, &required, subject, not_before, now)
        {
            tracing::debug!("device certificate status read from current replica");
            return Ok(state);
        }
        tracing::debug!("device certificate replica unavailable or behind, reading primary");
    }
    read(&mut primary, subject, not_before, now)
}

/// Checks replay before opening the replica's tenant transaction.
fn read_current_replica(
    connection: &mut PgConnection,
    required: &WalPosition,
    subject: &CertificateSubject,
    not_before: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Option<CertificateAuthorityState>, RepositoryError> {
    let replay = diesel::sql_query(
        "SELECT coalesce(pg_is_in_recovery() AND pg_last_wal_replay_lsn() >= $1::pg_lsn, false) AS current",
    )
    .bind::<Text, _>(&required.lsn)
    .get_result::<ReplicaReplay>(connection)?;
    if !replay.current {
        return Ok(None);
    }
    read(connection, subject, not_before, now).map(Some)
}

/// Checks one subject and its revocation cutoff in a tenant transaction.
pub(crate) fn read(
    connection: &mut PgConnection,
    subject: &CertificateSubject,
    not_before: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<CertificateAuthorityState, RepositoryError> {
    let row = TenantTx::run(connection, subject.scope.tenant_id, |connection| {
        let row = diesel::sql_query(
            "SELECT mp_auth.read_device_certificate_status($1,$2,$3,$4,$5,$6,$7) AS status",
        )
        .bind::<SqlUuid, _>(subject.scope.tenant_id)
        .bind::<SqlUuid, _>(subject.scope.host_app_id)
        .bind::<SqlUuid, _>(subject.device_key_id)
        .bind::<SqlUuid, _>(subject.user_id)
        .bind::<Binary, _>(RedactedBind(subject.public_key.as_slice()))
        .bind::<Timestamptz, _>(not_before)
        .bind::<Timestamptz, _>(now)
        .get_result::<StatusRow>(connection)?;
        Ok(row)
    })?;
    let state = match row.status.as_str() {
        "active" => CertificateAuthorityState::Active,
        "inactive" => CertificateAuthorityState::Inactive,
        "superseded" => CertificateAuthorityState::Superseded,
        _ => {
            return Err(RepositoryError::Internal(
                "invalid certificate authority state".into(),
            ))
        }
    };
    tracing::debug!(?state, "device certificate status resolved");
    Ok(state)
}
