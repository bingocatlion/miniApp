//! Durable, per-application protocol ID allocation.

#[cfg(feature = "scylla-backend")]
use std::sync::Arc;

#[cfg(feature = "postgres")]
use diesel::{
    pg::PgConnection,
    r2d2::{ConnectionManager, Pool},
};
#[cfg(feature = "scylla-backend")]
use scylla::client::session::Session;

#[cfg(feature = "postgres")]
mod postgres;
#[cfg(feature = "scylla-backend")]
mod scylla_backend;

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
const ALLOCATOR_RANGES: [(&str, i64, i64); 4] = [
    (PEER_TYPE_USER, USER_MIN_ID, USER_MAX_ID),
    (PEER_TYPE_CHAT, CHAT_MIN_ID, CHAT_MAX_ID),
    (PEER_TYPE_CHANNEL, CHANNEL_MIN_ID, CHANNEL_MAX_ID),
    (
        PEER_TYPE_SECRET_CHAT,
        SECRET_CHAT_MIN_ID,
        SECRET_CHAT_MAX_ID,
    ),
];

/// Error returned by a storage-backed protocol allocator.
#[derive(Debug, thiserror::Error)]
pub enum ProtocolIdAllocationError {
    #[cfg(feature = "postgres")]
    #[error(transparent)]
    Postgres(#[from] diesel::result::Error),
    #[cfg(feature = "postgres")]
    #[error(transparent)]
    Pool(#[from] diesel::r2d2::PoolError),
    #[error("Query error: {0}")]
    Query(String),
    #[error("Validation error: {0}")]
    Validation(String),
    #[error("Internal error: {0}")]
    Internal(String),
}

#[cfg(feature = "postgres")]
type PgPool = Pool<ConnectionManager<PgConnection>>;

#[derive(Clone)]
enum Backend {
    #[cfg(feature = "postgres")]
    Postgres(PgPool),
    #[cfg(feature = "scylla-backend")]
    Scylla(Arc<Session>),
}

/// Allocates IDs from a host-provided pool or ScyllaDB session.
#[derive(Clone)]
pub struct ProtocolIdAllocator {
    backend: Backend,
}

impl ProtocolIdAllocator {
    /// Uses PostgreSQL with the caller's connection pool.
    #[cfg(feature = "postgres")]
    pub fn from_postgres(pool: PgPool) -> Self {
        Self {
            backend: Backend::Postgres(pool),
        }
    }

    /// Uses ScyllaDB with the caller's keyspace configured on the session.
    #[cfg(feature = "scylla-backend")]
    pub fn from_scylla(session: Arc<Session>) -> Self {
        Self {
            backend: Backend::Scylla(session),
        }
    }

    /// Seeds missing protocol ID ranges while preserving every existing counter.
    pub async fn ensure_schema(&self, app_id: i64) -> Result<(), ProtocolIdAllocationError> {
        match &self.backend {
            #[cfg(feature = "postgres")]
            Backend::Postgres(pool) => postgres::ensure_schema(pool, app_id).await,
            #[cfg(feature = "scylla-backend")]
            Backend::Scylla(session) => scylla_backend::ensure_schema(session, app_id).await,
        }
    }

    /// Reserves the next available protocol user ID for an application.
    pub async fn allocate_user_id(&self, app_id: i64) -> Result<i64, ProtocolIdAllocationError> {
        match &self.backend {
            #[cfg(feature = "postgres")]
            Backend::Postgres(pool) => postgres::allocate_user_id(pool, app_id).await,
            #[cfg(feature = "scylla-backend")]
            Backend::Scylla(session) => scylla_backend::allocate_user_id(session, app_id).await,
        }
    }
}
