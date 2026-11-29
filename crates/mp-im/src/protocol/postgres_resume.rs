//! PostgreSQL storage for detached Wire2 v2 sessions.

use diesel::sql_types::{BigInt, Binary, Bool, Integer, SmallInt, Text, Uuid as SqlUuid};
use diesel::{OptionalExtension, QueryableByName, RunQueryDsl};
use im_protocol::server::session_auth::{
    AuthFuture, AuthenticatedIdentity, PlatformChannelBinding, SharedResumeEntry,
    SharedResumeStore, SharedResumeTake,
};
use im_protocol::wire2::control::{error_code, Status};
use im_protocol::wire2::resume::{Redeemed, ResumeGate};
use im_protocol::wire2::PushResumeState;
use prost::Message;
use uuid::Uuid;

use diesel::r2d2::{ConnectionManager, Pool};
use diesel::PgConnection;

type PgPool = Pool<ConnectionManager<PgConnection>>;

/// Shares detached v2 sessions through an IM PostgreSQL pool.
pub struct PostgresResumeStore(PgPool);

impl PostgresResumeStore {
    /// Uses the caller's pool and the installed IM resume migration.
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    /// Prunes one bounded batch and reports whether the database filled it.
    pub async fn purge_expired(&self) -> Result<bool, Status> {
        let pool = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(|_| unavailable())?;
            let batch: PurgeBatch =
                diesel::sql_query("SELECT ab_im.purge_expired_wire2_resumes() AS more")
                    .get_result(&mut conn)
                    .map_err(|_| unavailable())?;
            tracing::debug!(full_batch = batch.more, "pruned expired Wire2 resume state");
            Ok(batch.more)
        })
        .await
        .map_err(|_| unavailable())?
    }
}

#[derive(QueryableByName)]
struct TakenResume {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    device_id: i64,
    #[diesel(sql_type = BigInt)]
    protocol_session_id: i64,
    #[diesel(sql_type = SqlUuid)]
    auth_session_id: Uuid,
    #[diesel(sql_type = Text)]
    account_ref: String,
    #[diesel(sql_type = BigInt)]
    session_expires_at_us: i64,
    #[diesel(sql_type = SmallInt)]
    gate: i16,
    #[diesel(sql_type = Binary)]
    push_state: Vec<u8>,
    #[diesel(sql_type = Bool)]
    expired: bool,
}

#[derive(Clone, PartialEq, Message)]
struct StoredPush {
    #[prost(uint64, tag = "1")]
    sequence: u64,
    #[prost(bytes = "vec", tag = "2")]
    message: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
struct StoredPushState {
    #[prost(uint64, tag = "1")]
    next_push_seq: u64,
    #[prost(uint64, tag = "2")]
    peer_acked_push_seq: u64,
    #[prost(message, repeated, tag = "3")]
    unacked: Vec<StoredPush>,
    #[prost(bytes = "vec", repeated, tag = "4")]
    buffered: Vec<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "5")]
    platform_noise_key_hash: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "6")]
    device_auth_session_id: Option<Vec<u8>>,
}

impl StoredPushState {
    /// Encodes all retained push frames without serializing traffic keys or cursor state.
    fn encode_state(state: PushResumeState, binding: Option<PlatformChannelBinding>) -> Vec<u8> {
        Self {
            next_push_seq: state.next_push_seq,
            peer_acked_push_seq: state.peer_acked_push_seq,
            unacked: state
                .unacked
                .into_iter()
                .map(|(sequence, message)| StoredPush { sequence, message })
                .collect(),
            buffered: state.buffered,
            platform_noise_key_hash: binding.map(|binding| binding.noise_key_hash.to_vec()),
            device_auth_session_id: binding
                .and_then(|binding| binding.device_auth_session_id)
                .map(|id| id.as_bytes().to_vec()),
        }
        .encode_to_vec()
    }

    /// Rejects persisted counters or replay lists that could not describe a real link.
    fn decode_state(bytes: &[u8]) -> Option<(PushResumeState, Option<PlatformChannelBinding>)> {
        let stored = Self::decode(bytes).ok()?;
        let outstanding = stored
            .next_push_seq
            .checked_sub(stored.peer_acked_push_seq)?
            .checked_sub(1)?;
        if usize::try_from(outstanding).ok()? != stored.unacked.len()
            || stored
                .unacked
                .iter()
                .enumerate()
                .any(|(index, push)| push.sequence != stored.peer_acked_push_seq + index as u64 + 1)
        {
            return None;
        }
        let binding = match (
            stored.platform_noise_key_hash,
            stored.device_auth_session_id,
        ) {
            (Some(hash), device_id) => Some(PlatformChannelBinding {
                noise_key_hash: hash.try_into().ok()?,
                device_auth_session_id: match device_id {
                    Some(id) => Some(Uuid::from_slice(&id).ok().filter(|id| !id.is_nil())?),
                    None => None,
                },
            }),
            (None, None) => None,
            (None, Some(_)) => return None,
        };
        Some((
            PushResumeState {
                next_push_seq: stored.next_push_seq,
                peer_acked_push_seq: stored.peer_acked_push_seq,
                unacked: stored
                    .unacked
                    .into_iter()
                    .map(|push| (push.sequence, push.message))
                    .collect(),
                buffered: stored.buffered,
            },
            binding,
        ))
    }
}

impl TakenResume {
    /// Restores the record while discarding the expired or unusable entry already claimed.
    fn restore(self) -> SharedResumeTake {
        if self.expired {
            return SharedResumeTake::Expired;
        }
        let gate = match self.gate {
            0 => ResumeGate::Pending,
            1 => ResumeGate::Synchronized,
            2 => ResumeGate::FileTransferOnly,
            _ => return SharedResumeTake::Missing,
        };
        let Some((push, platform_binding)) = StoredPushState::decode_state(&self.push_state) else {
            tracing::warn!("invalid persisted Wire2 push state");
            return SharedResumeTake::Missing;
        };
        SharedResumeTake::Found(Redeemed {
            identity: AuthenticatedIdentity {
                tenant_id: self.tenant_id.to_string(),
                app_id: self.app_id,
                user_id: self.user_id,
                device_id: self.device_id,
                platform_binding,
                session_id: self.protocol_session_id,
                auth_session_id: self.auth_session_id.to_string(),
                account_ref: self.account_ref,
                session_expires_at_us: self.session_expires_at_us,
            },
            push,
            gate: Some(gate),
        })
    }
}

/// Returns a stable error for repository or blocking executor failure.
fn unavailable() -> Status {
    Status {
        code: error_code::UNAVAILABLE,
        safe_message: "RESUME_STORE_UNAVAILABLE".into(),
        retryable: true,
        retry_after_ms: 1_000,
        ..Default::default()
    }
}

impl SharedResumeStore for PostgresResumeStore {
    /// Writes the snapshot in the authenticated app's tenant transaction.
    fn save(&self, entry: SharedResumeEntry) -> AuthFuture<'_, ()> {
        let pool = self.0.clone();
        Box::pin(async move {
            let tenant_id =
                Uuid::parse_str(&entry.identity.tenant_id).map_err(|_| unavailable())?;
            let authorization_id =
                Uuid::parse_str(&entry.identity.auth_session_id).map_err(|_| unavailable())?;
            let ttl = i32::try_from(entry.ttl_ms).map_err(|_| unavailable())?;
            tokio::task::spawn_blocking(move || {
                let not_bound = || diesel::result::Error::NotFound;
                let mut conn = pool.get().map_err(|_| not_bound())?;
                crate::tenancy::run_for_app(&mut conn, entry.identity.app_id, |_| not_bound(), |tx, mapped_tenant| {
                    if mapped_tenant != tenant_id {
                        return Err(not_bound());
                    }
                    let gate = match entry.gate {
                        ResumeGate::Pending => 0,
                        ResumeGate::Synchronized => 1,
                        ResumeGate::FileTransferOnly => 2,
                    };
                    diesel::sql_query(
                        "INSERT INTO ab_im.wire2_resume_sessions (
                            token_hash, app_ref, static_key_hash, tenant_id, app_id, user_id, device_id,
                            protocol_session_id, auth_session_id, account_ref, session_expires_at_us,
                            gate, push_state, expires_at
                         ) VALUES (
                            $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13,
                            clock_timestamp() + $14 * interval '1 millisecond'
                         )",
                    )
                    .bind::<Binary, _>(entry.token_hash.as_slice())
                    .bind::<Text, _>(entry.app_ref)
                    .bind::<Binary, _>(entry.static_key_hash.as_slice())
                    .bind::<SqlUuid, _>(tenant_id)
                    .bind::<BigInt, _>(entry.identity.app_id)
                    .bind::<BigInt, _>(entry.identity.user_id)
                    .bind::<BigInt, _>(entry.identity.device_id)
                    .bind::<BigInt, _>(entry.identity.session_id)
                    .bind::<SqlUuid, _>(authorization_id)
                    .bind::<Text, _>(entry.identity.account_ref)
                    .bind::<BigInt, _>(entry.identity.session_expires_at_us)
                    .bind::<SmallInt, _>(gate)
                    .bind::<Binary, _>(StoredPushState::encode_state(
                        entry.push, entry.identity.platform_binding,
                    ))
                    .bind::<Integer, _>(ttl)
                    .execute(tx)?;
                    Ok(())
                })
            })
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())
        })
    }

    /// Claims one matching token without exposing read access to the cache table.
    fn take<'a>(
        &'a self,
        token_hash: [u8; 32],
        app_ref: &'a str,
        static_key_hash: [u8; 32],
    ) -> AuthFuture<'a, SharedResumeTake> {
        let pool = self.0.clone();
        let app_ref = app_ref.to_owned();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let mut conn = pool
                    .get_timeout(std::time::Duration::from_secs(1))
                    .map_err(|_| unavailable())?;
                let row: Option<TakenResume> =
                    diesel::sql_query("SELECT * FROM ab_im.take_wire2_resume($1, $2, $3)")
                        .bind::<Binary, _>(token_hash.as_slice())
                        .bind::<Text, _>(app_ref)
                        .bind::<Binary, _>(static_key_hash.as_slice())
                        .get_result(&mut conn)
                        .optional()
                        .map_err(|_| unavailable())?;
                Ok(row.map_or(SharedResumeTake::Missing, TakenResume::restore))
            })
            .await
            .map_err(|_| unavailable())?
        })
    }
}

#[derive(QueryableByName)]
struct PurgeBatch {
    #[diesel(sql_type = Bool)]
    more: bool,
}
