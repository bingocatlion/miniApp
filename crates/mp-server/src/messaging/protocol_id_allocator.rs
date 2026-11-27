#![allow(dead_code)]

use crate::repository::{DatabaseBackend, DatabaseManager, RepositoryError};

pub const USER_MAX_ID: i64 = 0xffffffffff;
pub const USER_MIN_ID: i64 = 0x10000;

pub const CHAT_MAX_ID: i64 = 0xe8d4a50fff;
pub const CHAT_MIN_ID: i64 = 0x10000;

pub const CHANNEL_MAX_ID: i64 = 0xe854a51000;
pub const CHANNEL_MIN_ID: i64 = 0x10000;

pub const SECRET_CHAT_MAX_ID: i64 = 0x7fffffff;
pub const SECRET_CHAT_MIN_ID: i64 = -0x80000000;

const PEER_TYPE_USER: &str = "user";
const PEER_TYPE_CHAT: &str = "chat";
const PEER_TYPE_CHANNEL: &str = "channel";
const PEER_TYPE_SECRET_CHAT: &str = "secret_chat";
const MAX_ALLOCATE_RETRIES: usize = 32;

#[derive(Clone)]
pub struct ProtocolIdAllocator {
    #[cfg(feature = "diesel-backend")]
    pool: Option<crate::db::DbPool>,
    #[cfg(feature = "scylla-backend")]
    scylla_session: Option<std::sync::Arc<scylla::client::session::Session>>,
}

impl ProtocolIdAllocator {
    /// Reserves or reads the verified platform subject's global ID inside the caller's tenant transaction.
    #[cfg(feature = "diesel-backend")]
    pub fn allocate_platform_user_id_in_tx(
        conn: &mut crate::db::DbConnection,
        tenant_id: uuid::Uuid,
        subject_id: uuid::Uuid,
    ) -> Result<Option<i64>, RepositoryError> {
        use diesel::sql_types::{BigInt, Nullable, Uuid as SqlUuid};
        use diesel::RunQueryDsl;

        #[derive(diesel::QueryableByName)]
        struct UserId {
            #[diesel(sql_type = Nullable<BigInt>)]
            im_user_id: Option<i64>,
        }

        let row = diesel::sql_query("SELECT mp_im.allocate_protocol_user($1, $2) AS im_user_id")
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(subject_id)
            .get_result::<UserId>(conn)?;
        tracing::debug!(%tenant_id, allocated = row.im_user_id.is_some(), "resolved platform IM user ID");
        Ok(row.im_user_id)
    }

    pub fn from_database_manager(db_manager: &DatabaseManager) -> Result<Self, RepositoryError> {
        match db_manager.backend() {
            #[cfg(feature = "diesel-backend")]
            DatabaseBackend::Diesel | DatabaseBackend::MySql | DatabaseBackend::Sqlite => {
                let pool = db_manager.diesel_pool().ok_or_else(|| {
                    RepositoryError::Configuration(
                        "diesel pool is missing for protocol id allocator".to_string(),
                    )
                })?;
                Ok(Self {
                    pool: Some(pool.clone()),
                    #[cfg(feature = "scylla-backend")]
                    scylla_session: None,
                })
            }
            #[cfg(feature = "scylla-backend")]
            DatabaseBackend::ScyllaDB => {
                let session = db_manager.scylla_session().ok_or_else(|| {
                    RepositoryError::Configuration(
                        "ScyllaDB session is missing for protocol id allocator".to_string(),
                    )
                })?;
                Ok(Self {
                    #[cfg(feature = "diesel-backend")]
                    pool: None,
                    scylla_session: Some(session),
                })
            }
            _ => Err(RepositoryError::Configuration(
                "protocol id allocator backend is not compiled".to_string(),
            )),
        }
    }

    pub async fn ensure_schema(&self, app_id: i64) -> Result<(), RepositoryError> {
        #[cfg(feature = "scylla-backend")]
        if let Some(session) = &self.scylla_session {
            return Self::ensure_scylla_schema(session, app_id).await;
        }

        #[cfg(feature = "diesel-backend")]
        {
            let pool = self.pool.clone().ok_or_else(|| {
                RepositoryError::Configuration(
                    "SQL pool is missing for protocol id allocator".to_string(),
                )
            })?;
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                Self::ensure_schema_with_conn(&mut conn, app_id).map(|_| ())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        }

        #[cfg(not(feature = "diesel-backend"))]
        {
            Err(RepositoryError::Configuration(
                "protocol id allocator requires SQL backend".to_string(),
            ))
        }
    }

    pub async fn allocate_user_id(&self, app_id: i64) -> Result<i64, RepositoryError> {
        #[cfg(feature = "scylla-backend")]
        if let Some(session) = &self.scylla_session {
            return Self::allocate_scylla_user_id(session, app_id).await;
        }

        #[cfg(feature = "diesel-backend")]
        {
            let pool = self.pool.clone().ok_or_else(|| {
                RepositoryError::Configuration(
                    "SQL pool is missing for protocol id allocator".to_string(),
                )
            })?;
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let table = Self::ensure_schema_with_conn(&mut conn, app_id)?;

                for _ in 0..MAX_ALLOCATE_RETRIES {
                    let (candidate, _min_id, _max_id) =
                        Self::select_allocator_with_conn(&mut conn, table, app_id, PEER_TYPE_USER)?;
                    if !(USER_MIN_ID..=USER_MAX_ID).contains(&candidate) {
                        return Err(RepositoryError::Validation(format!(
                            "user id allocator exhausted: next_id={} range=[{}, {}]",
                            candidate, USER_MIN_ID, USER_MAX_ID
                        )));
                    }

                    let bumped = Self::bump_allocator_with_conn(
                        &mut conn,
                        table,
                        app_id,
                        PEER_TYPE_USER,
                        candidate,
                        candidate + 1,
                    )?;
                    if bumped == 0 {
                        continue;
                    }

                    return Ok(candidate);
                }

                Err(RepositoryError::Internal(
                    "failed to allocate protocol user id after retries".to_string(),
                ))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        }

        #[cfg(not(feature = "diesel-backend"))]
        {
            let _ = app_id;
            Err(RepositoryError::Configuration(
                "protocol id allocator requires SQL backend".to_string(),
            ))
        }
    }
}

#[cfg(feature = "scylla-backend")]
mod scylla_impl {
    use scylla::{
        client::session::Session,
        response::query_result::QueryResult,
        value::{CqlValue, Row},
    };

    use super::{
        ProtocolIdAllocator, RepositoryError, CHANNEL_MAX_ID, CHANNEL_MIN_ID, CHAT_MAX_ID,
        CHAT_MIN_ID, MAX_ALLOCATE_RETRIES, PEER_TYPE_CHANNEL, PEER_TYPE_CHAT,
        PEER_TYPE_SECRET_CHAT, PEER_TYPE_USER, SECRET_CHAT_MAX_ID, SECRET_CHAT_MIN_ID, USER_MAX_ID,
        USER_MIN_ID,
    };

    fn allocator_rows() -> [(&'static str, i64, i64); 4] {
        [
            (PEER_TYPE_USER, USER_MIN_ID, USER_MAX_ID),
            (PEER_TYPE_CHAT, CHAT_MIN_ID, CHAT_MAX_ID),
            (PEER_TYPE_CHANNEL, CHANNEL_MIN_ID, CHANNEL_MAX_ID),
            (
                PEER_TYPE_SECRET_CHAT,
                SECRET_CHAT_MIN_ID,
                SECRET_CHAT_MAX_ID,
            ),
        ]
    }

    fn lwt_applied(result: QueryResult) -> Result<bool, RepositoryError> {
        let rows = result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        let row = rows
            .maybe_first_row::<Row>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .ok_or_else(|| RepositoryError::Query("Scylla allocator LWT returned no row".into()))?;
        match row.columns.first() {
            Some(Some(CqlValue::Boolean(applied))) => Ok(*applied),
            _ => Err(RepositoryError::Query(
                "Scylla allocator LWT did not contain [applied]".into(),
            )),
        }
    }

    impl ProtocolIdAllocator {
        pub(super) async fn ensure_scylla_schema(
            session: &std::sync::Arc<Session>,
            app_id: i64,
        ) -> Result<(), RepositoryError> {
            session
                .query_unpaged(
                    "CREATE TABLE IF NOT EXISTS protocol_id_allocators (\
                        app_id bigint,\
                        peer_type text,\
                        next_id bigint,\
                        min_id bigint,\
                        max_id bigint,\
                        PRIMARY KEY (app_id, peer_type)\
                    )",
                    &[],
                )
                .await
                .map_err(|error| RepositoryError::Query(error.to_string()))?;
            for (peer_type, min_id, max_id) in allocator_rows() {
                session
                    .query_unpaged(
                        "INSERT INTO protocol_id_allocators (app_id, peer_type, next_id, min_id, max_id) \
                         VALUES (?, ?, ?, ?, ?) IF NOT EXISTS",
                        (app_id, peer_type, min_id, min_id, max_id),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
            }
            Ok(())
        }

        pub(super) async fn allocate_scylla_user_id(
            session: &std::sync::Arc<Session>,
            app_id: i64,
        ) -> Result<i64, RepositoryError> {
            Self::ensure_scylla_schema(session, app_id).await?;
            for _ in 0..MAX_ALLOCATE_RETRIES {
                let result = session
                    .query_unpaged(
                        "SELECT next_id, min_id, max_id FROM protocol_id_allocators \
                         WHERE app_id = ? AND peer_type = ?",
                        (app_id, PEER_TYPE_USER),
                    )
                    .await
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                let rows = result
                    .into_rows_result()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?;
                let (next_id, min_id, max_id) = rows
                    .maybe_first_row::<(i64, i64, i64)>()
                    .map_err(|error| RepositoryError::Query(error.to_string()))?
                    .ok_or_else(|| {
                        RepositoryError::Internal("Scylla allocator row disappeared".into())
                    })?;
                if min_id != USER_MIN_ID || max_id != USER_MAX_ID {
                    return Err(RepositoryError::Validation(
                        "Scylla user allocator has invalid configured range".into(),
                    ));
                }
                if !(USER_MIN_ID..=USER_MAX_ID).contains(&next_id) {
                    return Err(RepositoryError::Validation(format!(
                        "user id allocator exhausted: next_id={next_id} range=[{USER_MIN_ID}, {USER_MAX_ID}]"
                    )));
                }
                let applied = lwt_applied(
                    session
                        .query_unpaged(
                            "UPDATE protocol_id_allocators SET next_id = ? \
                             WHERE app_id = ? AND peer_type = ? IF next_id = ?",
                            (next_id + 1, app_id, PEER_TYPE_USER, next_id),
                        )
                        .await
                        .map_err(|error| RepositoryError::Query(error.to_string()))?,
                )?;
                if applied {
                    return Ok(next_id);
                }
            }
            Err(RepositoryError::Internal(
                "failed to allocate Scylla protocol user id after retries".into(),
            ))
        }
    }
}

#[cfg(feature = "diesel-backend")]
mod sql_impl {
    use diesel::prelude::*;
    use diesel::sql_types::{BigInt, Text};

    use super::{
        CHANNEL_MAX_ID, CHANNEL_MIN_ID, CHAT_MAX_ID, CHAT_MIN_ID, PEER_TYPE_CHANNEL,
        PEER_TYPE_CHAT, PEER_TYPE_SECRET_CHAT, PEER_TYPE_USER, SECRET_CHAT_MAX_ID,
        SECRET_CHAT_MIN_ID, USER_MAX_ID, USER_MIN_ID,
    };
    use crate::repository::RepositoryError;

    #[derive(QueryableByName)]
    struct AllocatorRow {
        #[diesel(sql_type = Text)]
        pub peer_type: String,
        #[diesel(sql_type = BigInt)]
        pub next_id: i64,
        #[diesel(sql_type = BigInt)]
        pub min_id: i64,
        #[diesel(sql_type = BigInt)]
        pub max_id: i64,
    }

    impl super::ProtocolIdAllocator {
        /// Ensures allocator and user-mapping tables exist with app_id-partitioned schema,
        /// and seeds the four peer-type rows for the given app_id.
        /// Seeds missing allocation ranges in the authoritative table without changing existing counters.
        pub(super) fn ensure_schema_with_conn(
            conn: &mut crate::db::DbConnection,
            app_id: i64,
        ) -> Result<&'static str, RepositoryError> {
            let table = Self::allocator_table(conn)?;
            if table == "protocol_id_allocators" {
                diesel::sql_query(Self::create_allocator_table_sql()).execute(conn)?;
            }

            Self::seed_allocator_row(
                conn,
                table,
                app_id,
                PEER_TYPE_USER,
                USER_MIN_ID,
                USER_MAX_ID,
            )?;
            Self::seed_allocator_row(
                conn,
                table,
                app_id,
                PEER_TYPE_CHAT,
                CHAT_MIN_ID,
                CHAT_MAX_ID,
            )?;
            Self::seed_allocator_row(
                conn,
                table,
                app_id,
                PEER_TYPE_CHANNEL,
                CHANNEL_MIN_ID,
                CHANNEL_MAX_ID,
            )?;
            Self::seed_allocator_row(
                conn,
                table,
                app_id,
                PEER_TYPE_SECRET_CHAT,
                SECRET_CHAT_MIN_ID,
                SECRET_CHAT_MAX_ID,
            )?;
            tracing::debug!(table, app_id, "protocol ID allocator ranges ready");
            Ok(table)
        }

        /// Selects one of two fixed identifiers and keeps shared connection search paths intact.
        fn allocator_table(
            conn: &mut crate::db::DbConnection,
        ) -> Result<&'static str, RepositoryError> {
            Ok(if crate::db::im_schema_installed(conn)? {
                "ab_im.protocol_id_allocators"
            } else {
                "protocol_id_allocators"
            })
        }

        pub(super) fn select_allocator_with_conn(
            conn: &mut crate::db::DbConnection,
            table: &'static str,
            app_id: i64,
            peer_type: &str,
        ) -> Result<(i64, i64, i64), RepositoryError> {
            let row = diesel::sql_query(Self::select_allocator_sql(table))
                .bind::<BigInt, _>(app_id)
                .bind::<Text, _>(peer_type)
                .get_result::<AllocatorRow>(conn)?;
            if row.peer_type != peer_type {
                return Err(RepositoryError::Internal(format!(
                    "allocator row mismatch: expected {}, got {}",
                    peer_type, row.peer_type
                )));
            }
            if row.min_id > row.max_id {
                return Err(RepositoryError::Validation(format!(
                    "allocator {} has invalid range [{}..{}]",
                    peer_type, row.min_id, row.max_id
                )));
            }
            Ok((row.next_id, row.min_id, row.max_id))
        }

        pub(super) fn bump_allocator_with_conn(
            conn: &mut crate::db::DbConnection,
            table: &'static str,
            app_id: i64,
            peer_type: &str,
            current_next: i64,
            new_next: i64,
        ) -> Result<usize, RepositoryError> {
            #[cfg(feature = "diesel-backend")]
            let affected = diesel::sql_query(Self::update_allocator_next_sql(table))
                .bind::<BigInt, _>(app_id)
                .bind::<Text, _>(peer_type)
                .bind::<BigInt, _>(current_next)
                .bind::<BigInt, _>(new_next)
                .execute(conn)?;

            Ok(affected)
        }

        pub(super) fn advance_allocator_floor_with_conn(
            conn: &mut crate::db::DbConnection,
            app_id: i64,
            peer_type: &str,
            floor_next: i64,
        ) -> Result<usize, RepositoryError> {
            #[cfg(feature = "diesel-backend")]
            let affected = diesel::sql_query(Self::advance_allocator_floor_sql(
                Self::allocator_table(conn)?,
            ))
            .bind::<BigInt, _>(floor_next)
            .bind::<BigInt, _>(app_id)
            .bind::<Text, _>(peer_type)
            .execute(conn)?;

            Ok(affected)
        }

        fn seed_allocator_row(
            conn: &mut crate::db::DbConnection,
            table: &'static str,
            app_id: i64,
            peer_type: &str,
            min_id: i64,
            max_id: i64,
        ) -> Result<(), RepositoryError> {
            diesel::sql_query(Self::insert_allocator_seed_sql(table))
                .bind::<BigInt, _>(app_id)
                .bind::<Text, _>(peer_type)
                .bind::<BigInt, _>(min_id)
                .bind::<BigInt, _>(min_id)
                .bind::<BigInt, _>(max_id)
                .execute(conn)?;
            Ok(())
        }

        // ── CREATE TABLE (allocator) ────────────────────────────────────

        #[cfg(feature = "diesel-backend")]
        fn create_allocator_table_sql() -> &'static str {
            "CREATE TABLE IF NOT EXISTS protocol_id_allocators (\
                app_id BIGINT NOT NULL DEFAULT 0,\
                peer_type VARCHAR(32) NOT NULL,\
                next_id BIGINT NOT NULL,\
                min_id BIGINT NOT NULL,\
                max_id BIGINT NOT NULL,\
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                PRIMARY KEY (app_id, peer_type),\
                CONSTRAINT chk_protocol_id_allocator_bounds CHECK (min_id <= next_id AND next_id <= max_id + 1)\
            )"
        }

        // ── INSERT seed row ─────────────────────────────────────────────

        #[cfg(feature = "diesel-backend")]
        fn insert_allocator_seed_sql(table: &'static str) -> String {
            format!(
                "INSERT INTO {table} (app_id, peer_type, next_id, min_id, max_id, updated_at) \
             VALUES ($1, $2, $3, $4, $5, NOW()) \
             ON CONFLICT (app_id, peer_type) DO NOTHING"
            )
        }

        // ── SELECT allocator ────────────────────────────────────────────

        #[cfg(feature = "diesel-backend")]
        fn select_allocator_sql(table: &'static str) -> String {
            format!(
                "SELECT peer_type, next_id, min_id, max_id \
             FROM {table} \
             WHERE app_id = $1 AND peer_type = $2"
            )
        }

        // ── UPDATE allocator next_id (CAS bump) ────────────────────────

        #[cfg(feature = "diesel-backend")]
        fn update_allocator_next_sql(table: &'static str) -> String {
            format!(
                "UPDATE {table} \
             SET next_id = $4, updated_at = NOW() \
             WHERE app_id = $1 AND peer_type = $2 AND next_id = $3"
            )
        }

        // ── ADVANCE allocator floor ─────────────────────────────────────

        #[cfg(feature = "diesel-backend")]
        fn advance_allocator_floor_sql(table: &'static str) -> String {
            format!(
                "UPDATE {table} \
             SET next_id = GREATEST(next_id, $1), updated_at = NOW() \
             WHERE app_id = $2 AND peer_type = $3"
            )
        }
    }
}
