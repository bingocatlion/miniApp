//! Current basic-group recipients inside the same transaction as roster changes.

use super::{membership::lock_group_row, GroupStorageError};
use diesel::{
    sql_types::{BigInt, Text, Uuid},
    PgConnection, RunQueryDsl,
};
use mp_kernel::im_session::AuthSessionScope;

const VIEW_MESSAGES: i64 = 1;
pub(crate) const GROUP_SEND_MESSAGES: i64 = 1 << 1;
pub(crate) const GROUP_SEND_PLAIN: i64 = 1 << 25;
pub(crate) const MAX_GROUP_TYPING_RECIPIENTS: usize = 199;

#[derive(diesel::QueryableByName)]
struct MessageMember {
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = Text)]
    role: String,
    #[diesel(sql_type = BigInt)]
    banned_rights: i64,
}

/// Locks the membership boundary and returns the group position, eligible recipients and sender restrictions.
pub(crate) fn lock_message_roster(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
) -> Result<(i64, Vec<i64>, i64), GroupStorageError> {
    let group = lock_group_row(tx, scope, group_id)?;
    let roster = diesel::sql_query(
        "SELECT p.user_id,p.role,p.banned_rights
         FROM ab_im.chat_participants p
         JOIN ab_im.group_member_period m ON
             (m.tenant_id,m.app_id,m.peer_id,m.user_id)=(p.tenant_id,p.app_id,p.chat_id,p.user_id)
             AND m.peer_type='chat' AND m.state='joined' AND m.left_pts IS NULL
         CROSS JOIN LATERAL mp_im.read_protocol_user_profile($1,$2,p.user_id) profile
         WHERE p.tenant_id=$1 AND p.app_id=$2 AND p.chat_id=$3
         ORDER BY p.user_id",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(group_id)
    .load::<MessageMember>(tx)?;
    let mut sender_restrictions = None;
    let mut recipients = Vec::with_capacity(roster.len());
    for member in roster {
        let restrictions = member.banned_rights
            | if member.role == "member" {
                group.default_restrictions
            } else {
                0
            };
        if restrictions & VIEW_MESSAGES == 0 {
            recipients.push(member.user_id);
            if member.user_id == scope.user_id {
                sender_restrictions = Some(restrictions);
            }
        }
    }
    let sender_restrictions = sender_restrictions
        .ok_or_else(|| GroupStorageError::Validation("GROUP_NOT_AVAILABLE".into()))?;
    Ok((group.pts, recipients, sender_restrictions))
}

/// Resolves an ordinary group's online-only audience under the membership mutation lock.
pub(crate) fn group_typing_recipients(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    starting: bool,
) -> Result<Vec<i64>, GroupStorageError> {
    super::membership::with_member_scope(
        conn,
        scope,
        group_id,
        scope.user_id,
        "GROUP_TYPING_INVALID",
        |tx| {
            let (_, mut recipients, restrictions) = lock_message_roster(tx, scope, group_id)?;
            if starting && restrictions & (GROUP_SEND_MESSAGES | GROUP_SEND_PLAIN) != 0 {
                return Err(GroupStorageError::Validation(
                    "GROUP_TYPING_FORBIDDEN".into(),
                ));
            }
            recipients.retain(|user| *user != scope.user_id);
            if recipients.len() > MAX_GROUP_TYPING_RECIPIENTS {
                return Err(GroupStorageError::Validation(
                    "GROUP_TYPING_ROSTER_TOO_LARGE".into(),
                ));
            }
            Ok(recipients)
        },
    )
}
