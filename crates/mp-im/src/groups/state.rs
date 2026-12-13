//! Atomic basic-group creation and account SEQ snapshots, independent of transport publication.

use super::{create_group, CreatedGroup, GroupStorageError};
use crate::tenancy;
use diesel::{
    sql_types::{BigInt, Binary, Integer, Text, Uuid},
    Connection, PgConnection, RunQueryDsl,
};
use im_protocol::protocol::{
    chat, chat_full, chat_participant, chat_participants, chat_photo, messages_chat_full, Chat,
    ChatCtor, ChatFull, ChatFullCtor, ChatParticipant, ChatParticipantCreatorCtor,
    ChatParticipantCtor, ChatParticipants, ChatParticipantsCtor, ChatPhoto, ChatPhotoEmptyCtor,
    MessagesChatFull, MessagesChatFullCtor, StateEntry,
};
use mp_kernel::im_session::AuthSessionScope;
use prost::Message;

/// One account's durable group snapshot, ready for publication only after the final commit.
#[derive(Debug, PartialEq)]
pub struct GroupStateUpdate {
    /// Application partition shared by the group and its recipient.
    pub app_id: i64,
    /// Member whose account owns this SEQ.
    pub user_id: i64,
    /// Inline MessagesChatFull bytes and the recipient's allocated account SEQ.
    pub entry: StateEntry,
}

/// The group metadata and durable initial snapshots committed in the same transaction.
#[derive(Debug, PartialEq)]
pub struct CreatedGroupWithState {
    /// The same canonical group and roster produced by the metadata operation.
    pub group: CreatedGroup,
    /// One snapshot per normalized member, ordered by full-width user ID.
    pub updates: Vec<GroupStateUpdate>,
}

/// Creates metadata and each member's account state atomically; never publishes before commit.
pub fn create_group_with_state(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    title: &str,
    members: &[i64],
) -> Result<CreatedGroupWithState, GroupStorageError> {
    conn.transaction(|tx| {
        let group = create_group(tx, scope, title, members)?;
        let updates = tenancy::run_for_tenant(tx, scope.tenant_id, |tx| {
            let date = diesel::sql_query("SELECT floor(extract(epoch FROM created_at))::integer AS date FROM ab_im.chats WHERE tenant_id=$1 AND app_id=$2 AND id=$3")
                .bind::<Uuid,_>(scope.tenant_id).bind::<BigInt,_>(scope.app_id).bind::<BigInt,_>(group.id)
                .get_result::<GroupDate>(tx)?.date;
            let mut updates = Vec::with_capacity(group.members.len());
            // The normalized roster locks account counters in the same order for concurrent groups.
            for &user_id in &group.members {
                let seq = diesel::sql_query("INSERT INTO ab_im.im_state_counters AS counter (tenant_id,app_id,user_id,seq,entries)
                    VALUES ($1,$2,$3,1,1) ON CONFLICT (tenant_id,app_id,user_id)
                    DO UPDATE SET seq=counter.seq+1, entries=counter.entries+1 RETURNING seq")
                    .bind::<Uuid,_>(scope.tenant_id).bind::<BigInt,_>(scope.app_id).bind::<BigInt,_>(user_id)
                    .get_result::<NextSeq>(tx)?.seq;
                let entry = StateEntry {
                    seq, entity_key: format!("chat:{}",group.id), removed:false,
                    data:Some(snapshot(&group,scope,user_id,date).encode_to_vec()), rev:1,
                };
                diesel::sql_query("INSERT INTO ab_im.im_state_entries (tenant_id,app_id,user_id,entity_key,seq,data,rev)
                    VALUES ($1,$2,$3,$4,$5,$6,1)")
                    .bind::<Uuid,_>(scope.tenant_id).bind::<BigInt,_>(scope.app_id).bind::<BigInt,_>(user_id)
                    .bind::<Text,_>(&entry.entity_key).bind::<BigInt,_>(seq).bind::<Binary,_>(entry.data.as_deref().expect("inline group snapshot"))
                    .execute(tx)?;
                updates.push(GroupStateUpdate { app_id:scope.app_id,user_id,entry });
            }
            tracing::debug!(app_id=scope.app_id, member_count=updates.len(), "stored initial group account snapshots in tenant transaction");
            Ok::<_,GroupStorageError>(updates)
        })?;
        Ok(CreatedGroupWithState { group, updates })
    })
}

/// Reads the original group creation time rather than assigning different recovery timestamps.
#[derive(diesel::QueryableByName)]
struct GroupDate {
    #[diesel(sql_type = Integer)]
    date: i32,
}

/// Retains the full-width account SEQ allocated while its row is locked.
#[derive(diesel::QueryableByName)]
struct NextSeq {
    #[diesel(sql_type = BigInt)]
    seq: i64,
}

/// Encodes a complete group and initial roster, with creator privileges specific to its recipient.
fn snapshot(
    group: &CreatedGroup,
    scope: &AuthSessionScope,
    recipient: i64,
    date: i32,
) -> MessagesChatFull {
    let participants = ChatParticipants {
        kind: Some(chat_participants::Kind::ChatParticipants(
            ChatParticipantsCtor {
                chat_id: group.id,
                version: 1,
                participants: group
                    .members
                    .iter()
                    .map(|&user_id| ChatParticipant {
                        kind: Some(if user_id == scope.user_id {
                            chat_participant::Kind::ChatParticipantCreator(
                                ChatParticipantCreatorCtor { user_id },
                            )
                        } else {
                            chat_participant::Kind::ChatParticipant(ChatParticipantCtor {
                                user_id,
                                inviter_id: scope.user_id,
                                date,
                            })
                        }),
                    })
                    .collect(),
            },
        )),
    };
    MessagesChatFull {
        kind: Some(messages_chat_full::Kind::MessagesChatFull(
            MessagesChatFullCtor {
                full_chat: Some(ChatFull {
                    kind: Some(chat_full::Kind::ChatFull(ChatFullCtor {
                        id: group.id,
                        participants: Some(participants),
                        notify_settings: Some(Default::default()),
                        ..Default::default()
                    })),
                }),
                chats: vec![Chat {
                    kind: Some(chat::Kind::Chat(ChatCtor {
                        id: group.id,
                        title: group.title.clone(),
                        creator: Some(recipient == scope.user_id),
                        left: Some(false),
                        deactivated: Some(false),
                        participants_count: group.members.len() as i32,
                        version: 1,
                        date,
                        app_id: Some(scope.app_id),
                        photo: Some(ChatPhoto {
                            kind: Some(chat_photo::Kind::ChatPhotoEmpty(ChatPhotoEmptyCtor {})),
                        }),
                        ..Default::default()
                    })),
                }],
                users: Vec::new(),
            },
        )),
    }
}

/// Stores complete current snapshots and an optional removed-account tombstone in account lock order.
pub(super) fn store_roster_state(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    current: &super::CurrentGroup,
    removed: Option<i64>,
) -> Result<Vec<GroupStateUpdate>, GroupStorageError> {
    let mut recipients: Vec<_> = current
        .members
        .iter()
        .map(|member| member.user_id)
        .collect();
    if let Some(user) = removed {
        recipients.push(user);
        recipients.sort_unstable();
    }
    recipients
        .into_iter()
        .map(|user| {
            let data = if removed == Some(user) {
                None
            } else {
                Some(
                    super::project_current_group(current, scope.app_id, user)
                        .and_then(|response| response.result)
                        .ok_or_else(|| {
                            GroupStorageError::Validation("GROUP_SNAPSHOT_INVALID".into())
                        })?
                        .encode_to_vec(),
                )
            };
            store_current_group_state(tx, scope, current.id, user, current.member_revision, data)
        })
        .collect()
}

/// Allocates account SEQ and replaces a group's latest retained value while holding the account lock.
fn store_current_group_state(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    user_id: i64,
    initial_rev: i64,
    data: Option<Vec<u8>>,
) -> Result<GroupStateUpdate, GroupStorageError> {
    let seq = diesel::sql_query(
        "INSERT INTO ab_im.im_state_counters AS counter (tenant_id,app_id,user_id,seq)
         VALUES ($1,$2,$3,1) ON CONFLICT (tenant_id,app_id,user_id)
         DO UPDATE SET seq=counter.seq+1 RETURNING seq",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(user_id)
    .get_result::<NextSeq>(tx)?
    .seq;
    let entity_key = format!("chat:{group_id}");
    let removed = data.is_none();
    let write = diesel::sql_query(
        "INSERT INTO ab_im.im_state_entries AS entry(tenant_id,app_id,user_id,entity_key,seq,removed,data,rev)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
         ON CONFLICT (tenant_id,app_id,user_id,entity_key) DO UPDATE
         SET seq=excluded.seq,removed=excluded.removed,data=excluded.data,
             rev=greatest(entry.rev+1,excluded.rev),updated_at=now()
         RETURNING rev,(xmax=0) AS inserted",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(user_id)
    .bind::<Text, _>(&entity_key)
    .bind::<BigInt, _>(seq)
    .bind::<diesel::sql_types::Bool, _>(removed)
    .bind::<diesel::sql_types::Nullable<Binary>, _>(data.as_deref())
    .bind::<BigInt, _>(initial_rev)
    .get_result::<StateWrite>(tx)?;
    if write.inserted {
        diesel::sql_query(
            "UPDATE ab_im.im_state_counters SET entries=entries+1
             WHERE tenant_id=$1 AND app_id=$2 AND user_id=$3",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(user_id)
        .execute(tx)?;
    }
    Ok(GroupStateUpdate {
        app_id: scope.app_id,
        user_id,
        entry: StateEntry {
            seq,
            entity_key,
            removed,
            data,
            rev: write.rev,
        },
    })
}

/// Returns the persisted entity revision and whether it contributes a new key.
#[derive(diesel::QueryableByName)]
struct StateWrite {
    #[diesel(sql_type = BigInt)]
    rev: i64,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    inserted: bool,
}
