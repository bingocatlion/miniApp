//! PostgreSQL contact request flow on `ab_im.user_contacts` (S4-C09, decision D10).
//!
//! State machine per directed relation owner -> contact: (none|declined|removed) -> requested -> accepted|declined.
//! Accepting also writes the reverse relation as accepted (both users see each other as contacts, like
//! Upstream importContacts rows). `source = host_mirror` relations are written only by the host bridge and are
//! read-only here. Every change bumps `revision` and `updated_at`. All statements run in the app's TenantTx.

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;

use crate::db::DbPool;
use crate::repository::diesel_impl::tenant_tx::TenantTx;
use crate::repository::{
    ContactRelation, ContactRequestRepository, ContactSource, ContactState, RepositoryError,
};
use crate::schema::user_contacts;

/// Diesel implementation of [`ContactRequestRepository`].
pub struct DieselContactRequestRepository {
    pool: DbPool,
}

impl DieselContactRequestRepository {
    /// Repository over the shared PostgreSQL pool.
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

type RelationRow = (i64, i64, i64, String, String, i64);

fn to_relation(row: RelationRow) -> Result<ContactRelation, RepositoryError> {
    Ok(ContactRelation {
        app_id: row.0,
        owner_user_id: row.1,
        contact_user_id: row.2,
        state: ContactState::parse(&row.3)?,
        source: ContactSource::parse(&row.4)?,
        revision: row.5,
    })
}

/// Loads (and locks, inside the caller's transaction) one relation.
fn load_relation(
    conn: &mut PgConnection,
    app_id: i64,
    owner: i64,
    contact: i64,
) -> Result<Option<ContactRelation>, RepositoryError> {
    user_contacts::table
        .filter(user_contacts::app_id.eq(app_id))
        .filter(user_contacts::owner_user_id.eq(owner))
        .filter(user_contacts::contact_user_id.eq(contact))
        .select((
            user_contacts::app_id,
            user_contacts::owner_user_id,
            user_contacts::contact_user_id,
            user_contacts::state,
            user_contacts::source,
            user_contacts::revision,
        ))
        .for_update()
        .first::<RelationRow>(conn)
        .optional()?
        .map(to_relation)
        .transpose()
}

/// Sets the state of a native relation (insert when missing), bumping revision; host mirrors are rejected.
fn write_state(
    conn: &mut PgConnection,
    app_id: i64,
    owner: i64,
    contact: i64,
    state: ContactState,
) -> Result<ContactRelation, RepositoryError> {
    let now = Utc::now();
    match load_relation(conn, app_id, owner, contact)? {
        Some(existing) if existing.source == ContactSource::HostMirror => {
            Err(RepositoryError::Validation(
                "host mirror contacts are read-only for native APIs".to_string(),
            ))
        }
        Some(existing) if existing.state == state => Ok(existing),
        Some(_) => {
            diesel::update(
                user_contacts::table
                    .filter(user_contacts::app_id.eq(app_id))
                    .filter(user_contacts::owner_user_id.eq(owner))
                    .filter(user_contacts::contact_user_id.eq(contact)),
            )
            .set((
                user_contacts::state.eq(state.as_str()),
                user_contacts::revision.eq(user_contacts::revision + 1),
                user_contacts::updated_at.eq(now),
            ))
            .execute(conn)?;
            load_relation(conn, app_id, owner, contact)?
                .ok_or_else(|| RepositoryError::Internal("contact relation vanished".to_string()))
        }
        None => {
            diesel::insert_into(user_contacts::table)
                .values((
                    user_contacts::app_id.eq(app_id),
                    user_contacts::owner_user_id.eq(owner),
                    user_contacts::contact_user_id.eq(contact),
                    user_contacts::created_at.eq(now),
                    user_contacts::source.eq(ContactSource::Native.as_str()),
                    user_contacts::state.eq(state.as_str()),
                    user_contacts::revision.eq(0_i64),
                    user_contacts::updated_at.eq(now),
                ))
                .execute(conn)?;
            load_relation(conn, app_id, owner, contact)?.ok_or_else(|| {
                RepositoryError::Internal("contact relation not written".to_string())
            })
        }
    }
}

fn validate_pair(app_id: i64, a: i64, b: i64) -> Result<(), RepositoryError> {
    if app_id < 0 || a <= 0 || b <= 0 || a == b {
        return Err(RepositoryError::Validation(
            "app_id must be >= 0 and user ids positive and distinct".to_string(),
        ));
    }
    Ok(())
}

#[async_trait]
impl ContactRequestRepository for DieselContactRequestRepository {
    async fn request_contact(
        &self,
        app_id: i64,
        user_id: i64,
        contact_user_id: i64,
    ) -> Result<ContactRelation, RepositoryError> {
        validate_pair(app_id, user_id, contact_user_id)?;
        tracing::debug!(app_id, "contact request: begin");
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_for_app(&mut conn, app_id, |c, _| {
                match load_relation(c, app_id, user_id, contact_user_id)? {
                    Some(existing)
                        if existing.source == ContactSource::Native
                            && matches!(
                                existing.state,
                                ContactState::Requested | ContactState::Accepted
                            ) =>
                    {
                        Ok(existing)
                    }
                    _ => write_state(c, app_id, user_id, contact_user_id, ContactState::Requested),
                }
            })
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn respond_contact(
        &self,
        app_id: i64,
        user_id: i64,
        requester_user_id: i64,
        accept: bool,
    ) -> Result<ContactRelation, RepositoryError> {
        validate_pair(app_id, user_id, requester_user_id)?;
        tracing::debug!(app_id, accept, "contact respond: begin");
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_for_app(&mut conn, app_id, |c, _| {
                match load_relation(c, app_id, requester_user_id, user_id)? {
                    Some(pending) if pending.state == ContactState::Requested => {
                        let state = if accept {
                            ContactState::Accepted
                        } else {
                            ContactState::Declined
                        };
                        let answered = write_state(c, app_id, requester_user_id, user_id, state)?;
                        if accept {
                            write_state(
                                c,
                                app_id,
                                user_id,
                                requester_user_id,
                                ContactState::Accepted,
                            )?;
                        }
                        tracing::info!(app_id, accept, "contact request answered");
                        Ok(answered)
                    }
                    _ => Err(RepositoryError::NotFound(
                        "no pending contact request".to_string(),
                    )),
                }
            })
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn contact_relation(
        &self,
        app_id: i64,
        owner_user_id: i64,
        contact_user_id: i64,
    ) -> Result<Option<ContactRelation>, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_for_app(&mut conn, app_id, |c, _| {
                load_relation(c, app_id, owner_user_id, contact_user_id)
            })
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }
}
