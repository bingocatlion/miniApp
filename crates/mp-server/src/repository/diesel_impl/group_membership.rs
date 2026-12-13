//! PostgreSQL member intervals, member revision and chat -> channel cutover (S4-C06/C07, decision D5).
//!
//! * Joining a chat/channel opens a `group_member_period` interval at the conversation's current pts and bumps
//!   `member_revision` (the frozen recipient-plan revision of 26 §2); leaving or being banned closes it. A rejoin
//!   opens a new interval, so history visibility is the union of the member's intervals.
//! * CutoverGroup: when a normal group would exceed its `max_participants` (200 by default, the 201st member), the
//!   chat moves to a new megagroup channel in one short metadata transaction: channel row
//!   (`migrated_from_chat_id`), members copied with their roles, chat cutover pointers set once
//!   (`migrated_to_channel_id`, `cut_message_id`; trigger guard_set_once) and a `group_migration` row in state
//!   `metadata_committed`. There is no automatic downgrade.
//!
//! The `*_in_tx` functions run inside the caller's transaction (participant repositories call them in the same
//! transaction as the participant row change).

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;

use crate::db::DbPool;
use crate::repository::diesel_impl::tenant_tx::TenantTx;
use crate::repository::{
    GroupCutover, GroupMembershipRepository, GroupPeer, MemberPeriod, RepositoryError,
};
use crate::schema::{
    channel_participants, channels, chat_participants, chats, group_member_period, group_migration,
};

/// Current pts of the conversation (`chats.pts` / `channels.pts`). Chat and channel ids are global (bigserial),
/// so the lookup is by id; `app_id` only labels the error log.
fn current_pts(
    conn: &mut PgConnection,
    app_id: i64,
    peer: GroupPeer,
) -> Result<i64, RepositoryError> {
    let pts = match peer {
        GroupPeer::Chat(id) => chats::table
            .filter(chats::id.eq(id))
            .select(chats::pts)
            .first::<i64>(conn)
            .optional()?,
        GroupPeer::Channel(id) => channels::table
            .filter(channels::id.eq(id))
            .select(channels::pts)
            .first::<i64>(conn)
            .optional()?,
    };
    let _ = app_id;
    pts.ok_or_else(|| {
        RepositoryError::NotFound(format!("{} {} not found", peer.peer_type(), peer.peer_id()))
    })
}

/// Bumps `member_revision` (monotonic, guard_monotonic) of the conversation.
fn bump_member_revision(
    conn: &mut PgConnection,
    app_id: i64,
    peer: GroupPeer,
) -> Result<(), RepositoryError> {
    let _ = app_id;
    match peer {
        GroupPeer::Chat(id) => diesel::update(chats::table.filter(chats::id.eq(id)))
            .set(chats::member_revision.eq(chats::member_revision + 1))
            .execute(conn)?,
        GroupPeer::Channel(id) => diesel::update(channels::table.filter(channels::id.eq(id)))
            .set(channels::member_revision.eq(channels::member_revision + 1))
            .execute(conn)?,
    };
    Ok(())
}

/// Opens a membership interval for `user_id` (no-op when one is already open) and bumps member_revision.
pub(crate) fn member_joined_in_tx(
    conn: &mut PgConnection,
    app_id: i64,
    peer: GroupPeer,
    user_id: i64,
) -> Result<(), RepositoryError> {
    let joined_pts = current_pts(conn, app_id, peer)?;
    let inserted = diesel::insert_into(group_member_period::table)
        .values((
            group_member_period::app_id.eq(app_id),
            group_member_period::peer_type.eq(peer.peer_type()),
            group_member_period::peer_id.eq(peer.peer_id()),
            group_member_period::user_id.eq(user_id),
            group_member_period::joined_pts.eq(joined_pts),
            group_member_period::state.eq("joined"),
        ))
        .on_conflict_do_nothing()
        .execute(conn)?;
    if inserted > 0 {
        bump_member_revision(conn, app_id, peer)?;
    }
    tracing::debug!(
        app_id,
        peer_type = peer.peer_type(),
        joined_pts,
        opened = inserted > 0,
        "member period open"
    );
    Ok(())
}

/// Closes the open membership interval of `user_id` at the conversation's current pts (`banned` or `left`).
pub(crate) fn member_left_in_tx(
    conn: &mut PgConnection,
    app_id: i64,
    peer: GroupPeer,
    user_id: i64,
    banned: bool,
) -> Result<(), RepositoryError> {
    let left_pts = current_pts(conn, app_id, peer)?;
    let closed = diesel::update(
        group_member_period::table
            .filter(group_member_period::app_id.eq(app_id))
            .filter(group_member_period::peer_type.eq(peer.peer_type()))
            .filter(group_member_period::peer_id.eq(peer.peer_id()))
            .filter(group_member_period::user_id.eq(user_id))
            .filter(group_member_period::state.eq("joined")),
    )
    .set((
        group_member_period::state.eq(if banned { "banned" } else { "left" }),
        group_member_period::left_pts.eq(Some(left_pts)),
        group_member_period::left_at.eq(Some(Utc::now())),
    ))
    .execute(conn)?;
    if closed > 0 {
        bump_member_revision(conn, app_id, peer)?;
    }
    tracing::debug!(
        app_id,
        peer_type = peer.peer_type(),
        left_pts,
        closed,
        "member period close"
    );
    Ok(())
}

/// Runs CutoverGroup when the chat now has more members than `max_participants`. Returns the cutover, if any.
pub(crate) fn cutover_if_over_capacity_in_tx(
    conn: &mut PgConnection,
    app_id: i64,
    chat_id: i64,
) -> Result<Option<GroupCutover>, RepositoryError> {
    // Chat ids are global (bigserial); upstream rows may carry the column-default app on the chat and the
    // configured default app on participants, so capacity is counted by chat id.
    let (max, migrated): (i32, Option<i64>) = chats::table
        .filter(chats::id.eq(chat_id))
        .select((chats::max_participants, chats::migrated_to_channel_id))
        .first(conn)?;
    if migrated.is_some() {
        return Ok(None);
    }
    let members: i64 = chat_participants::table
        .filter(chat_participants::chat_id.eq(chat_id))
        .count()
        .get_result(conn)?;
    if members <= i64::from(max) {
        return Ok(None);
    }
    tracing::info!(app_id, members, max, "chat over capacity: CutoverGroup");
    cutover_in_tx(conn, app_id, chat_id).map(Some)
}

/// Chat -> channel cutover inside the caller's transaction (see module docs). The chat is addressed by its global
/// id; the new channel, its members and the group_migration row belong to `app_id` (the caller's app).
pub(crate) fn cutover_in_tx(
    conn: &mut PgConnection,
    app_id: i64,
    chat_id: i64,
) -> Result<GroupCutover, RepositoryError> {
    #[allow(clippy::type_complexity)]
    let chat: (
        String,
        Option<String>,
        Option<String>,
        i64,
        i64,
        i64,
        i64,
        Option<i64>,
    ) = chats::table
        .filter(chats::id.eq(chat_id))
        .filter(chats::deleted_at.is_null())
        .select((
            chats::title,
            chats::photo_id,
            chats::about,
            chats::creator_id,
            chats::admin_rights_default,
            chats::banned_rights_default,
            chats::pts,
            chats::migrated_to_channel_id,
        ))
        .for_update()
        .first(conn)
        .optional()?
        .ok_or_else(|| RepositoryError::NotFound(format!("chat {chat_id} not found")))?;
    let (
        title,
        photo_id,
        about,
        creator_id,
        admin_rights_default,
        banned_rights_default,
        pts,
        migrated,
    ) = chat;
    if let Some(channel_id) = migrated {
        return Err(RepositoryError::AlreadyExists(format!(
            "chat {chat_id} already migrated to channel {channel_id}"
        )));
    }
    let now = Utc::now();
    let members: Vec<(i64, String, i64, i64, Option<i64>)> = chat_participants::table
        .filter(chat_participants::chat_id.eq(chat_id))
        .select((
            chat_participants::user_id,
            chat_participants::role,
            chat_participants::admin_rights,
            chat_participants::banned_rights,
            chat_participants::inviter_id,
        ))
        .load(conn)?;
    let channel_id: i64 = diesel::insert_into(channels::table)
        .values((
            channels::app_id.eq(app_id),
            channels::title.eq(&title),
            channels::channel_type.eq("megagroup"),
            channels::photo_id.eq(&photo_id),
            channels::about.eq(&about),
            channels::creator_id.eq(creator_id),
            channels::participant_count.eq(members.len() as i32),
            channels::admin_rights_default.eq(admin_rights_default),
            channels::banned_rights_default.eq(banned_rights_default),
            channels::migrated_from_chat_id.eq(Some(chat_id)),
            channels::created_at.eq(now),
            channels::updated_at.eq(now),
        ))
        .returning(channels::id)
        .get_result(conn)?;
    for (user_id, role, admin_rights, banned_rights, inviter_id) in &members {
        let channel_role = match role.as_str() {
            "creator" => "creator",
            "admin" => "admin",
            _ => "subscriber",
        };
        diesel::insert_into(channel_participants::table)
            .values((
                channel_participants::app_id.eq(app_id),
                channel_participants::channel_id.eq(channel_id),
                channel_participants::user_id.eq(*user_id),
                channel_participants::role.eq(channel_role),
                channel_participants::admin_rights.eq(*admin_rights),
                channel_participants::banned_rights.eq(*banned_rights),
                channel_participants::inviter_id.eq(*inviter_id),
                channel_participants::joined_at.eq(now),
            ))
            .execute(conn)?;
        member_joined_in_tx(conn, app_id, GroupPeer::Channel(channel_id), *user_id)?;
    }
    // The last message id of the chat route is the chat pts at the cut (upstream chat message ids follow chat pts).
    let cut_message_id = pts;
    diesel::update(chats::table.filter(chats::id.eq(chat_id)))
        .set((
            chats::migrated_to_channel_id.eq(Some(channel_id)),
            chats::cut_message_id.eq(Some(cut_message_id)),
            chats::revision.eq(chats::revision + 1),
            chats::updated_at.eq(now),
        ))
        .execute(conn)?;
    let route_epoch: i32 = group_migration::table
        .filter(group_migration::app_id.eq(app_id))
        .filter(group_migration::chat_id.eq(chat_id))
        .select(diesel::dsl::max(group_migration::route_epoch))
        .first::<Option<i32>>(conn)?
        .unwrap_or(0)
        + 1;
    diesel::insert_into(group_migration::table)
        .values((
            group_migration::app_id.eq(app_id),
            group_migration::chat_id.eq(chat_id),
            group_migration::route_epoch.eq(route_epoch),
            group_migration::channel_id.eq(channel_id),
            group_migration::cut_message_id.eq(cut_message_id),
        ))
        .execute(conn)?;
    tracing::info!(
        app_id,
        chat_id,
        channel_id,
        members = members.len(),
        "CutoverGroup committed"
    );
    Ok(GroupCutover {
        chat_id,
        channel_id,
        cut_message_id,
        route_epoch,
        members: members.len() as i64,
    })
}

/// Diesel implementation of [`GroupMembershipRepository`].
pub struct DieselGroupMembershipRepository {
    pool: DbPool,
}

impl DieselGroupMembershipRepository {
    /// Repository over the shared PostgreSQL pool.
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

type PeriodRow = (String, i64, i64, i64, Option<i64>, String);

fn to_period(row: PeriodRow) -> MemberPeriod {
    let peer = if row.0 == "channel" {
        GroupPeer::Channel(row.1)
    } else {
        GroupPeer::Chat(row.1)
    };
    MemberPeriod {
        peer,
        user_id: row.2,
        joined_pts: row.3,
        left_pts: row.4,
        state: row.5,
    }
}

#[async_trait]
impl GroupMembershipRepository for DieselGroupMembershipRepository {
    async fn member_periods(
        &self,
        app_id: i64,
        peer: GroupPeer,
        user_id: i64,
    ) -> Result<Vec<MemberPeriod>, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_for_app(&mut conn, app_id, |c, _| {
                let rows = group_member_period::table
                    .filter(group_member_period::app_id.eq(app_id))
                    .filter(group_member_period::peer_type.eq(peer.peer_type()))
                    .filter(group_member_period::peer_id.eq(peer.peer_id()))
                    .filter(group_member_period::user_id.eq(user_id))
                    .order((
                        group_member_period::joined_pts.asc(),
                        group_member_period::interval_ordinal.asc(),
                    ))
                    .select((
                        group_member_period::peer_type,
                        group_member_period::peer_id,
                        group_member_period::user_id,
                        group_member_period::joined_pts,
                        group_member_period::left_pts,
                        group_member_period::state,
                    ))
                    .load::<PeriodRow>(c)?;
                Ok(rows.into_iter().map(to_period).collect())
            })
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }

    async fn is_visible_to_member(
        &self,
        app_id: i64,
        peer: GroupPeer,
        user_id: i64,
        pts: i64,
    ) -> Result<bool, RepositoryError> {
        let periods = self.member_periods(app_id, peer, user_id).await?;
        Ok(periods
            .iter()
            .any(|p| pts > p.joined_pts && p.left_pts.is_none_or(|left| pts <= left)))
    }

    async fn cutover_chat_to_channel(
        &self,
        app_id: i64,
        chat_id: i64,
    ) -> Result<GroupCutover, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_for_app(&mut conn, app_id, |c, _| cutover_in_tx(c, app_id, chat_id))
        })
        .await
        .map_err(|e| RepositoryError::Internal(e.to_string()))?
    }
}
