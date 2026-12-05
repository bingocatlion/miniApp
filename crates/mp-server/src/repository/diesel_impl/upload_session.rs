//! Tenant-scoped persistence for multipart upload sessions.

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{Bool, Text, Uuid as SqlUuid};
use serde_json::Value;
use uuid::Uuid;

use crate::repository::RepositoryError;
use crate::schema::mp_file::upload_session;

use super::tenant_tx::TenantTx;

/// Metadata stored before the provider is asked to complete a multipart upload.
pub(crate) const COMPLETION_INTENT: &str = "_mp_completion_intent";

/// Purpose attached to a multipart upload at creation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadPurpose {
    UserFile,
    Package,
    Sticker,
    Export,
}

impl UploadPurpose {
    /// Returns the text expected by the database constraint.
    fn as_db_value(self) -> &'static str {
        match self {
            Self::UserFile => "user_file",
            Self::Package => "package",
            Self::Sticker => "sticker",
            Self::Export => "export",
        }
    }

    /// Decodes a stored purpose without guessing when the value is unfamiliar.
    fn from_db_value(value: &str) -> Result<Self, RepositoryError> {
        match value {
            "user_file" => Ok(Self::UserFile),
            "package" => Ok(Self::Package),
            "sticker" => Ok(Self::Sticker),
            "export" => Ok(Self::Export),
            _ => Err(RepositoryError::Serialization(
                "invalid upload purpose".into(),
            )),
        }
    }
}

/// The open state and the three terminal states of an upload session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadSessionState {
    Open,
    Completed,
    Aborted,
    Expired,
}

impl UploadSessionState {
    /// Returns the state value accepted by the database constraint.
    fn as_db_value(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Completed => "completed",
            Self::Aborted => "aborted",
            Self::Expired => "expired",
        }
    }

    /// Decodes a stored state from the database state machine.
    fn from_db_value(value: &str) -> Result<Self, RepositoryError> {
        match value {
            "open" => Ok(Self::Open),
            "completed" => Ok(Self::Completed),
            "aborted" => Ok(Self::Aborted),
            "expired" => Ok(Self::Expired),
            _ => Err(RepositoryError::Serialization(
                "invalid upload session state".into(),
            )),
        }
    }
}

/// Data persisted when a client starts a multipart upload.
#[derive(Clone)]
pub struct NewUploadSession {
    pub miniapp_id: Uuid,
    pub user_id: Option<Uuid>,
    pub file_id: Option<Uuid>,
    pub purpose: UploadPurpose,
    pub meta: Value,
    pub storage_upload_id: Option<String>,
    pub part_size: i32,
    pub total_size: i64,
    pub sha256: Option<[u8; 32]>,
    pub expires_at: DateTime<Utc>,
}

/// A durable session with its current state and recorded part numbers.
pub struct UploadSession {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub data: NewUploadSession,
    pub parts_done: Vec<i32>,
    pub state: UploadSessionState,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = upload_session)]
struct UploadSessionRow {
    id: Uuid,
    tenant_id: Uuid,
    miniapp_id: Uuid,
    user_id: Option<Uuid>,
    file_id: Option<Uuid>,
    purpose: String,
    meta: Value,
    storage_upload_id: Option<String>,
    part_size: i32,
    total_size: i64,
    parts_done: Vec<Option<i32>>,
    sha256: Option<Vec<u8>>,
    expires_at: DateTime<Utc>,
    state: String,
}

impl TryFrom<UploadSessionRow> for UploadSession {
    type Error = RepositoryError;

    /// Builds the domain value and checks that stored parts and hashes have usable shapes.
    fn try_from(row: UploadSessionRow) -> Result<Self, Self::Error> {
        let parts_done = row
            .parts_done
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| RepositoryError::Serialization("null upload part number".into()))?;
        let sha256 = row
            .sha256
            .map(|bytes| bytes.try_into())
            .transpose()
            .map_err(|_| RepositoryError::Serialization("invalid upload checksum length".into()))?;
        Ok(Self {
            id: row.id,
            tenant_id: row.tenant_id,
            data: NewUploadSession {
                miniapp_id: row.miniapp_id,
                user_id: row.user_id,
                file_id: row.file_id,
                purpose: UploadPurpose::from_db_value(&row.purpose)?,
                meta: row.meta,
                storage_upload_id: row.storage_upload_id,
                part_size: row.part_size,
                total_size: row.total_size,
                sha256,
                expires_at: row.expires_at,
            },
            parts_done,
            state: UploadSessionState::from_db_value(&row.state)?,
        })
    }
}

/// PostgreSQL operations for upload sessions. All queries require a tenant.
pub struct UploadSessionRepository;

impl UploadSessionRepository {
    /// Selects a bounded batch under the file worker's cross-tenant policy.
    pub(crate) fn expired_candidates(
        conn: &mut PgConnection,
        cutoff: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<(Uuid, Uuid)>, RepositoryError> {
        use upload_session::dsl as table;
        Ok(table::upload_session
            .filter(table::state.eq(UploadSessionState::Open.as_db_value()))
            .filter(table::expires_at.lt(cutoff))
            .order((table::expires_at.asc(), table::id.asc()))
            .limit(limit)
            .select((table::tenant_id, table::id))
            .load(conn)?)
    }

    /// Rechecks eligibility without waiting on an active completion or cancellation.
    pub(crate) fn find_expired_locked(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        id: Uuid,
        cutoff: DateTime<Utc>,
    ) -> Result<Option<UploadSession>, RepositoryError> {
        use upload_session::dsl as table;
        let row = table::upload_session
            .filter(table::tenant_id.eq(tenant_id))
            .filter(table::id.eq(id))
            .filter(table::state.eq(UploadSessionState::Open.as_db_value()))
            .filter(table::expires_at.lt(cutoff))
            .for_update()
            .skip_locked()
            .select(UploadSessionRow::as_select())
            .first(conn)
            .optional()?;
        row.map(UploadSession::try_from).transpose()
    }

    /// Reads and locks an upload inside the caller's tenant transaction.
    pub(crate) fn find_locked(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<UploadSession>, RepositoryError> {
        use upload_session::dsl as table;
        let row = table::upload_session
            .filter(table::tenant_id.eq(tenant_id))
            .filter(table::id.eq(id))
            .for_update()
            .select(UploadSessionRow::as_select())
            .first(conn)
            .optional()?;
        row.map(UploadSession::try_from).transpose()
    }

    /// Locks the single user-file upload matching the file address in the current app.
    pub(crate) fn find_file_locked(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        miniapp_id: Uuid,
        file_id: Uuid,
    ) -> Result<Option<UploadSession>, RepositoryError> {
        use upload_session::dsl as table;
        let mut rows = table::upload_session
            .filter(table::tenant_id.eq(tenant_id))
            .filter(table::miniapp_id.eq(miniapp_id))
            .filter(table::purpose.eq(UploadPurpose::UserFile.as_db_value()))
            .filter(table::file_id.eq(file_id))
            .limit(2)
            .for_update()
            .select(UploadSessionRow::as_select())
            .load(conn)?;
        rows.pop()
            .filter(|_| rows.is_empty())
            .map(UploadSession::try_from)
            .transpose()
    }

    /// Serializes reservations for a destination and checks for another open finalization.
    pub(crate) fn destination_reserved(
        conn: &mut PgConnection,
        session: &UploadSession,
        bucket: &str,
        key: &str,
    ) -> Result<bool, RepositoryError> {
        #[derive(QueryableByName)]
        struct Reservation {
            #[diesel(sql_type = Bool)]
            reserved: bool,
        }

        diesel::sql_query(concat!(
            "SELECT pg_advisory_xact_lock(hashtextextended(",
            "concat('mp_file.upload:', $1::uuid, ':', $2, ':', $3), 0))"
        ))
        .bind::<SqlUuid, _>(session.tenant_id)
        .bind::<Text, _>(bucket)
        .bind::<Text, _>(key)
        .execute(conn)?;
        Ok(diesel::sql_query(concat!(
            "SELECT EXISTS (SELECT 1 FROM mp_file.upload_session ",
            "WHERE tenant_id = $1 AND id <> $2 AND state = 'open' ",
            "AND meta->>'bucket' = $3 AND meta->>'storage_key' = $4 ",
            "AND cardinality(parts_done) > 0 AND jsonb_exists(meta, $5)) AS reserved"
        ))
        .bind::<SqlUuid, _>(session.tenant_id)
        .bind::<SqlUuid, _>(session.id)
        .bind::<Text, _>(bucket)
        .bind::<Text, _>(key)
        .bind::<Text, _>(COMPLETION_INTENT)
        .get_result::<Reservation>(conn)?
        .reserved)
    }

    /// Persists a guarded update to an open row already locked by the caller.
    pub(crate) fn save_locked(
        conn: &mut PgConnection,
        session: &UploadSession,
    ) -> Result<(), RepositoryError> {
        use upload_session::dsl as table;
        let target = table::upload_session
            .filter(table::tenant_id.eq(session.tenant_id))
            .filter(table::id.eq(session.id))
            .filter(table::state.eq(UploadSessionState::Open.as_db_value()));
        let updated = diesel::update(target)
            .set((
                table::state.eq(session.state.as_db_value()),
                table::meta.eq(&session.data.meta),
                table::parts_done.eq(&session.parts_done),
            ))
            .execute(conn)?;
        if updated != 1 {
            return Err(RepositoryError::NotFound(
                "locked open upload session".into(),
            ));
        }
        Ok(())
    }

    /// Creates an open session and returns the inserted row.
    pub fn create(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        session: &NewUploadSession,
    ) -> Result<UploadSession, RepositoryError> {
        TenantTx::run(conn, tenant_id, |conn| {
            use upload_session::dsl as table;
            let row = diesel::insert_into(table::upload_session)
                .values((
                    table::tenant_id.eq(tenant_id),
                    table::miniapp_id.eq(session.miniapp_id),
                    table::user_id.eq(session.user_id),
                    table::file_id.eq(session.file_id),
                    table::purpose.eq(session.purpose.as_db_value()),
                    table::meta.eq(&session.meta),
                    table::storage_upload_id.eq(session.storage_upload_id.as_deref()),
                    table::part_size.eq(session.part_size),
                    table::total_size.eq(session.total_size),
                    table::sha256.eq(session.sha256.as_ref().map(|value| value.as_slice())),
                    table::expires_at.eq(session.expires_at),
                ))
                .returning(UploadSessionRow::as_returning())
                .get_result(conn)?;
            tracing::debug!(target: "repository.upload_session", session_id = %row.id, "created upload session");
            UploadSession::try_from(row)
        })
    }

    /// Finds a session in the given tenant.
    pub fn find(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<UploadSession>, RepositoryError> {
        TenantTx::run(conn, tenant_id, |conn| {
            use upload_session::dsl as table;
            let row = table::upload_session
                .filter(table::tenant_id.eq(tenant_id))
                .filter(table::id.eq(id))
                .select(UploadSessionRow::as_select())
                .first(conn)
                .optional()?;
            tracing::debug!(target: "repository.upload_session", session_id = %id, found = row.is_some(), "looked up upload session");
            row.map(UploadSession::try_from).transpose()
        })
    }

    /// Changes an open session to one of its terminal states.
    ///
    /// Returns `None` when the session is missing in this tenant or already terminal.
    pub fn transition_open(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        id: Uuid,
        terminal_state: UploadSessionState,
    ) -> Result<Option<UploadSession>, RepositoryError> {
        if terminal_state == UploadSessionState::Open {
            return Err(RepositoryError::Validation(
                "upload transition requires a terminal state".into(),
            ));
        }
        TenantTx::run(conn, tenant_id, |conn| {
            use upload_session::dsl as table;
            let scoped_open = table::upload_session
                .filter(table::tenant_id.eq(tenant_id))
                .filter(table::id.eq(id))
                .filter(table::state.eq(UploadSessionState::Open.as_db_value()));
            let row = diesel::update(scoped_open)
                .set(table::state.eq(terminal_state.as_db_value()))
                .returning(UploadSessionRow::as_returning())
                .get_result(conn)
                .optional()?;
            tracing::debug!(target: "repository.upload_session", session_id = %id, ?terminal_state, updated = row.is_some(), "transitioned upload session");
            row.map(UploadSession::try_from).transpose()
        })
    }
}
