//! Restricted PostgreSQL contracts for current basic-group membership writes.

use super::{connection, scope};
use diesel::{connection::SimpleConnection, sql_types::BigInt, RunQueryDsl};
use im_protocol::protocol::{chat_full, chat_participants, messages_chat_full, MessagesChatFull};
use mp_im::{
    envelope::sync::{read_account_state, AccountStateDifference},
    groups::{create_group_with_state, invite_group_member, read_group},
};
use prost::Message;

const BOB: i64 = 9007199254740994;
const CAROL: i64 = 9007199254740995;

/// A creator can grant and revoke basic administrator rights without replay resurrecting them.
#[test]
fn should_persist_current_admin_permissions_and_replay_only_the_original_receipt() {
    use mp_im::groups::{remove_group_member_once, set_group_admin_once, GroupStorageError};

    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let owner = scope();
    let bob = mp_kernel::im_session::AuthSessionScope {
        user_id: BOB,
        ..owner.clone()
    };
    let carol = mp_kernel::im_session::AuthSessionScope {
        user_id: CAROL,
        ..owner.clone()
    };
    let id = create_group_with_state(&mut conn, &owner, "群管理员", &[BOB, CAROL])
        .unwrap()
        .group
        .id;
    let promote = uuid::Uuid::new_v4();
    assert!(matches!(
        set_group_admin_once(&mut conn, &bob, promote, id, CAROL, true),
        Err(GroupStorageError::Validation(reason)) if reason == "GROUP_ROLE_FORBIDDEN"
    ));
    let granted = set_group_admin_once(&mut conn, &owner, promote, id, BOB, true).unwrap();
    assert!(granted.changed && !granted.replayed);
    assert_eq!(granted.member_revision, 2);
    assert_eq!(
        granted
            .updates
            .iter()
            .map(|update| update.user_id)
            .collect::<Vec<_>>(),
        [owner.user_id, BOB, CAROL]
    );
    assert!(granted.updates.iter().all(|update| update.entry.rev == 2));
    let current = read_group(&mut conn, &carol, id).unwrap();
    let member = current
        .members
        .iter()
        .find(|member| member.user_id == BOB)
        .unwrap();
    assert_eq!(
        (member.role.as_str(), member.admin_rights),
        ("admin", (1 << 4) | (1 << 5))
    );
    assert_eq!(current.revision, 0);
    assert!(invite_group_member(&mut conn, &bob, id, CAROL)
        .unwrap()
        .is_empty());
    assert!(matches!(
        set_group_admin_once(&mut conn, &bob, uuid::Uuid::new_v4(), id, CAROL, true),
        Err(GroupStorageError::Validation(reason)) if reason == "GROUP_ROLE_FORBIDDEN"
    ));
    assert!(matches!(
        set_group_admin_once(&mut conn, &owner, promote, id, BOB, false),
        Err(GroupStorageError::Validation(reason)) if reason == "GROUP_MEMBER_REQUEST_CONFLICT"
    ));
    let revoked =
        set_group_admin_once(&mut conn, &owner, uuid::Uuid::new_v4(), id, BOB, false).unwrap();
    assert!(revoked.changed);
    assert_eq!(revoked.member_revision, 3);

    let mut replacement = connection();
    replacement.batch_execute("SET ROLE ab_im_app").unwrap();
    let replacement_owner = mp_kernel::im_session::AuthSessionScope {
        device_id: owner.device_id + 1,
        auth_session_id: uuid::Uuid::new_v4(),
        ..owner
    };
    let replay =
        set_group_admin_once(&mut replacement, &replacement_owner, promote, id, BOB, true).unwrap();
    assert!(replay.replayed && replay.changed && replay.updates.is_empty());
    assert_eq!(replay.member_revision, 2);
    let current = read_group(&mut replacement, &carol, id).unwrap();
    let member = current
        .members
        .iter()
        .find(|member| member.user_id == BOB)
        .unwrap();
    assert_eq!((member.role.as_str(), member.admin_rights), ("member", 0));
    assert_eq!(current.member_revision, 3);
    assert!(matches!(
        remove_group_member_once(&mut replacement, &bob, uuid::Uuid::new_v4(), id, CAROL),
        Err(GroupStorageError::Validation(reason)) if reason == "GROUP_REMOVE_FORBIDDEN"
    ));
    assert!(matches!(
        set_group_admin_once(&mut replacement, &replacement_owner, uuid::Uuid::new_v4(), id, replacement_owner.user_id, false),
        Err(GroupStorageError::Validation(reason)) if reason == "GROUP_ROLE_FORBIDDEN"
    ));
}

/// Projects the same complete roster into current reads and each account's durable state.
#[test]
fn should_commit_invited_member_and_replace_group_state_for_every_current_member() {
    // given
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let creator = scope();
    let group = create_group_with_state(&mut conn, &creator, "邀请合同", &[BOB]).unwrap();
    let id = group.group.id;
    let carol = mp_kernel::im_session::AuthSessionScope {
        user_id: CAROL,
        ..creator.clone()
    };

    // when
    let updates = invite_group_member(&mut conn, &creator, id, CAROL).unwrap();

    // then
    let current = read_group(&mut conn, &carol, id).unwrap();
    assert_eq!((current.revision, current.member_revision), (0, 2));
    assert_eq!(
        current
            .members
            .iter()
            .map(|m| m.user_id)
            .collect::<Vec<_>>(),
        [creator.user_id, BOB, CAROL]
    );
    assert_eq!(current.members[2].inviter_id, Some(creator.user_id));
    assert_eq!(current.members[2].role, "member");
    assert_eq!(
        updates.iter().map(|u| u.user_id).collect::<Vec<_>>(),
        [creator.user_id, BOB, CAROL]
    );
    for update in updates {
        let recipient = mp_kernel::im_session::AuthSessionScope {
            user_id: update.user_id,
            ..creator.clone()
        };
        let AccountStateDifference::Page { entries, .. } =
            read_account_state(&mut conn, &recipient, 0, Some(100)).unwrap()
        else {
            panic!("expected retained group state");
        };
        let group_entries: Vec<_> = entries
            .iter()
            .filter(|entry| entry.entity_key == format!("chat:{id}"))
            .collect();
        assert_eq!(group_entries, [&update.entry]);
        assert_eq!(update.entry.rev, 2);
        let data = update.entry.data.unwrap();
        let Some(messages_chat_full::Kind::MessagesChatFull(body)) =
            MessagesChatFull::decode(data.as_slice()).unwrap().kind
        else {
            panic!("expected full group");
        };
        let Some(chat_full::Kind::ChatFull(full)) = body.full_chat.unwrap().kind else {
            panic!("expected group detail");
        };
        let Some(chat_participants::Kind::ChatParticipants(roster)) =
            full.participants.unwrap().kind
        else {
            panic!("expected group roster");
        };
        assert_eq!(roster.participants.len(), 3);
        let mut observer = connection();
        let counter = diesel::sql_query("SELECT user_id,seq,entries::bigint AS entries FROM ab_im.im_state_counters WHERE app_id=$1 AND user_id=$2")
            .bind::<BigInt,_>(creator.app_id).bind::<BigInt,_>(recipient.user_id)
            .get_result::<super::StateCounter>(&mut observer).unwrap();
        let count = diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.im_state_entries WHERE app_id=$1 AND user_id=$2")
            .bind::<BigInt,_>(creator.app_id).bind::<BigInt,_>(recipient.user_id)
            .get_result::<super::Scalar>(&mut observer).unwrap();
        assert_eq!(counter.entries, count.value);
    }
}

/// An existing ban is independent of the current message position and survives a later invitation.
#[test]
fn should_deny_inviting_a_banned_member_even_after_the_group_message_position_advances() {
    // given
    let mut conn = connection();
    let creator = scope();
    let group = create_group_with_state(&mut conn, &creator, "已封禁成员", &[BOB, CAROL]).unwrap();
    let id = group.group.id;
    diesel::sql_query(
        "DELETE FROM ab_im.chat_participants WHERE app_id=$1 AND chat_id=$2 AND user_id=$3",
    )
    .bind::<BigInt, _>(creator.app_id)
    .bind::<BigInt, _>(id)
    .bind::<BigInt, _>(CAROL)
    .execute(&mut conn)
    .unwrap();
    diesel::sql_query(
        "UPDATE ab_im.group_member_period SET state='banned',left_pts=1,left_at=now()
        WHERE app_id=$1 AND peer_type='chat' AND peer_id=$2 AND user_id=$3",
    )
    .bind::<BigInt, _>(creator.app_id)
    .bind::<BigInt, _>(id)
    .bind::<BigInt, _>(CAROL)
    .execute(&mut conn)
    .unwrap();
    diesel::sql_query("UPDATE ab_im.chats SET pts=2,participant_count=2,member_revision=2 WHERE app_id=$1 AND id=$2")
        .bind::<BigInt,_>(creator.app_id).bind::<BigInt,_>(id).execute(&mut conn).unwrap();
    let before = super::group_state_footprint(&mut conn);
    conn.batch_execute("SET ROLE ab_im_app").unwrap();

    // when
    let outcome = invite_group_member(&mut conn, &creator, id, CAROL);

    // then
    assert!(
        matches!(outcome, Err(mp_im::groups::GroupStorageError::Validation(reason))
        if reason == "GROUP_MEMBER_NOT_AVAILABLE"),
        "invitation must preserve the ban"
    );
    conn.batch_execute("RESET ROLE").unwrap();
    assert_eq!(super::group_state_footprint(&mut conn), before);
}

/// Serializes simultaneous requests for a target and advances roster revision and account SEQ once.
#[test]
fn should_commit_only_one_roster_change_when_two_devices_invite_the_same_member() {
    use std::sync::{Arc, Barrier};
    // given
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let creator = scope();
    let created = create_group_with_state(&mut conn, &creator, "并发邀请", &[BOB]).unwrap();
    let id = created.group.id;
    let barrier = Arc::new(Barrier::new(2));
    // when
    let calls: Vec<_> = (0..2)
        .map(|index| {
            let barrier = Arc::clone(&barrier);
            let actor = mp_kernel::im_session::AuthSessionScope {
                device_id: creator.device_id + index,
                auth_session_id: uuid::Uuid::new_v4(),
                ..creator.clone()
            };
            std::thread::spawn(move || {
                let mut conn = connection();
                conn.batch_execute("SET ROLE ab_im_app").unwrap();
                barrier.wait();
                invite_group_member(&mut conn, &actor, id, CAROL).unwrap()
            })
        })
        .collect();
    let mut updates: Vec<_> = calls.into_iter().map(|call| call.join().unwrap()).collect();
    updates.sort_unstable_by_key(Vec::len);
    // then
    assert!(updates[0].is_empty());
    assert_eq!(updates[1].len(), 3);
    let current = read_group(&mut conn, &creator, id).unwrap();
    assert_eq!((current.revision, current.member_revision), (0, 2));
    for original in created.updates {
        let update = updates[1]
            .iter()
            .find(|entry| entry.user_id == original.user_id)
            .unwrap();
        assert_eq!(update.entry.seq, original.entry.seq + 1);
    }
}

/// Rejects an invite from either an ordinary member or an administrator without its specific right.
#[test]
fn should_gate_invitations_on_the_current_callers_role_and_invite_bit() {
    use mp_im::groups::GroupStorageError;
    // given
    let mut conn = connection();
    let creator = scope();
    let bob = mp_kernel::im_session::AuthSessionScope {
        user_id: BOB,
        ..creator.clone()
    };
    let group = create_group_with_state(&mut conn, &creator, "邀请权限", &[BOB]).unwrap();
    let id = group.group.id;
    for rights in [None, Some(16), Some(32)] {
        if let Some(rights) = rights {
            diesel::sql_query(
                "UPDATE ab_im.chat_participants SET role='admin',admin_rights=$4
                WHERE app_id=$1 AND chat_id=$2 AND user_id=$3",
            )
            .bind::<BigInt, _>(creator.app_id)
            .bind::<BigInt, _>(id)
            .bind::<BigInt, _>(BOB)
            .bind::<BigInt, _>(rights)
            .execute(&mut conn)
            .unwrap();
        }
        let before = super::group_state_footprint(&mut conn);
        conn.batch_execute("SET ROLE ab_im_app").unwrap();
        // when
        let result = invite_group_member(&mut conn, &bob, id, CAROL);
        // then
        if rights == Some(32) {
            assert_eq!(result.unwrap().len(), 3);
            let current = read_group(&mut conn, &bob, id).unwrap();
            assert_eq!(
                current
                    .members
                    .iter()
                    .find(|m| m.user_id == CAROL)
                    .unwrap()
                    .inviter_id,
                Some(BOB)
            );
        } else {
            assert!(
                matches!(result,Err(GroupStorageError::Validation(reason)) if reason=="GROUP_INVITE_FORBIDDEN")
            );
        }
        conn.batch_execute("RESET ROLE").unwrap();
        if rights != Some(32) {
            assert_eq!(super::group_state_footprint(&mut conn), before);
        }
    }
}

/// A late state write failure rolls back the invitation, membership interval and earlier recipients.
#[test]
fn should_roll_back_the_invitation_when_the_last_recipient_state_cannot_be_saved() {
    use diesel::Connection;
    use mp_im::groups::GroupStorageError;
    // given
    let mut conn = connection();
    let creator = scope();
    let group = create_group_with_state(&mut conn, &creator, "邀请回滚", &[BOB]).unwrap();
    let id = group.group.id;
    let before = super::group_state_footprint(&mut conn);
    let result = conn.transaction::<(), diesel::result::Error, _>(|tx| {
        tx.batch_execute(&format!(
            "CREATE FUNCTION ab_im.reject_invited_state() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RAISE EXCEPTION 'fixture blocks invited state'; END; $$;
             CREATE TRIGGER reject_invited_state BEFORE INSERT ON ab_im.im_state_entries
             FOR EACH ROW WHEN (NEW.app_id = 901 AND NEW.user_id = {CAROL} AND NEW.entity_key = 'chat:{id}')
             EXECUTE FUNCTION ab_im.reject_invited_state();
             SET LOCAL ROLE ab_im_app;"
        ))?;
        // when
        let outcome = invite_group_member(tx, &creator, id, CAROL);
        // then: inspect the database before rolling back just the fixture's trigger.
        assert!(matches!(outcome, Err(GroupStorageError::Database(_))));
        tx.batch_execute("RESET ROLE")?;
        assert_eq!(super::group_state_footprint(tx), before);
        assert_eq!(read_group(tx, &creator, id).unwrap().member_revision, 1);
        Err(diesel::result::Error::RollbackTransaction)
    });
    assert!(matches!(
        result,
        Err(diesel::result::Error::RollbackTransaction)
    ));
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    assert_eq!(
        invite_group_member(&mut conn, &creator, id, CAROL)
            .unwrap()
            .len(),
        3
    );
}

/// An unknown confirmation can be retried after removal without reinstating the old invitation.
#[test]
fn should_replay_an_invite_receipt_after_removal_without_rejoining_or_allocating_state() {
    use mp_im::groups::invite_group_member_once;
    // given
    let mut conn = connection();
    let creator = scope();
    let group = create_group_with_state(&mut conn, &creator, "邀请回执", &[BOB]).unwrap();
    let id = group.group.id;
    let operation = uuid::Uuid::new_v4();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let original = invite_group_member_once(&mut conn, &creator, operation, id, CAROL).unwrap();
    assert!(original.changed);
    assert!(!original.replayed);
    assert_eq!(original.member_revision, 2);
    assert_eq!(original.updates.len(), 3);
    conn.batch_execute("RESET ROLE").unwrap();
    diesel::sql_query(
        "DELETE FROM ab_im.chat_participants WHERE app_id=$1 AND chat_id=$2 AND user_id=$3",
    )
    .bind::<BigInt, _>(creator.app_id)
    .bind::<BigInt, _>(id)
    .bind::<BigInt, _>(CAROL)
    .execute(&mut conn)
    .unwrap();
    diesel::sql_query(
        "UPDATE ab_im.group_member_period SET state='left',left_pts=1,left_at=now()
        WHERE app_id=$1 AND peer_type='chat' AND peer_id=$2 AND user_id=$3",
    )
    .bind::<BigInt, _>(creator.app_id)
    .bind::<BigInt, _>(id)
    .bind::<BigInt, _>(CAROL)
    .execute(&mut conn)
    .unwrap();
    diesel::sql_query("UPDATE ab_im.chats SET pts=2,participant_count=2,member_revision=3 WHERE app_id=$1 AND id=$2")
        .bind::<BigInt,_>(creator.app_id).bind::<BigInt,_>(id).execute(&mut conn).unwrap();
    let before = super::group_state_footprint(&mut conn);
    let mut replacement = connection();
    replacement.batch_execute("SET ROLE ab_im_app").unwrap();
    let actor = mp_kernel::im_session::AuthSessionScope {
        device_id: creator.device_id + 1,
        auth_session_id: uuid::Uuid::new_v4(),
        ..creator
    };

    // when
    let replay = invite_group_member_once(&mut replacement, &actor, operation, id, CAROL).unwrap();

    // then
    assert!(replay.changed && replay.replayed);
    assert_eq!(replay.member_revision, original.member_revision);
    assert!(replay.updates.is_empty());
    let current = read_group(&mut replacement, &actor, id).unwrap();
    assert_eq!(current.member_revision, 3);
    assert_eq!(
        current
            .members
            .iter()
            .map(|m| m.user_id)
            .collect::<Vec<_>>(),
        [actor.user_id, BOB]
    );
    assert_eq!(super::group_state_footprint(&mut conn), before);
}

/// Removal makes the latest account state a payload-free tombstone and closes the existing interval.
#[test]
fn should_commit_group_removal_and_replace_the_removed_accounts_state_with_a_tombstone() {
    use mp_im::groups::{remove_group_member, GroupStorageError};
    // given
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let creator = scope();
    let created = create_group_with_state(&mut conn, &creator, "移除合同", &[BOB, CAROL]).unwrap();
    let id = created.group.id;
    let target = mp_kernel::im_session::AuthSessionScope {
        user_id: CAROL,
        ..creator.clone()
    };

    // when
    let updates = remove_group_member(&mut conn, &creator, id, CAROL).unwrap();

    // then
    assert_eq!(
        updates.iter().map(|u| u.user_id).collect::<Vec<_>>(),
        [creator.user_id, BOB, CAROL]
    );
    for (previous, current) in created.updates.iter().zip(&updates) {
        assert_eq!(current.entry.seq, previous.entry.seq + 1);
        assert!(current.entry.rev > previous.entry.rev);
        let recipient = mp_kernel::im_session::AuthSessionScope {
            user_id: current.user_id,
            ..creator.clone()
        };
        let AccountStateDifference::Page { entries, .. } =
            read_account_state(&mut conn, &recipient, previous.entry.seq, Some(50)).unwrap()
        else {
            panic!("expected recoverable state page");
        };
        assert_eq!(entries, [current.entry.clone()]);
        if current.user_id == CAROL {
            assert!(current.entry.removed);
            assert!(current.entry.data.is_none());
        } else {
            assert!(!current.entry.removed);
            assert!(current
                .entry
                .data
                .as_ref()
                .is_some_and(|bytes| !bytes.is_empty()));
        }
    }
    let current = read_group(&mut conn, &creator, id).unwrap();
    assert_eq!((current.revision, current.member_revision), (0, 2));
    assert_eq!(
        current
            .members
            .iter()
            .map(|m| m.user_id)
            .collect::<Vec<_>>(),
        [creator.user_id, BOB]
    );
    assert!(matches!(read_group(&mut conn,&target,id),
        Err(GroupStorageError::Validation(reason)) if reason=="GROUP_NOT_AVAILABLE"));
    let mut observer = connection();
    let closed = diesel::sql_query(
        "SELECT count(*)::bigint AS value FROM ab_im.group_member_period
        WHERE app_id=$1 AND peer_type='chat' AND peer_id=$2 AND user_id=$3
          AND state='left' AND joined_pts=0 AND left_pts=0 AND left_at IS NOT NULL",
    )
    .bind::<BigInt, _>(creator.app_id)
    .bind::<BigInt, _>(id)
    .bind::<BigInt, _>(CAROL)
    .get_result::<super::Scalar>(&mut observer)
    .unwrap()
    .value;
    assert_eq!(closed, 1);
}

/// Current roles and the explicit ban-users permission govern removal, with a separate self-leave rule.
#[test]
fn should_enforce_current_member_permissions_and_protect_the_group_creator_from_removal() {
    use diesel::sql_types::Text;
    use mp_im::groups::{remove_group_member, GroupStorageError};
    // given
    let mut observer = connection();
    let creator = scope();
    let bob = mp_kernel::im_session::AuthSessionScope {
        user_id: BOB,
        ..creator.clone()
    };
    for (role, rights, subject_role, target, allowed) in [
        ("member", 0, "member", CAROL, false),
        ("admin", 32, "member", CAROL, false),
        ("admin", 16, "admin", CAROL, false),
        ("admin", 16, "member", creator.user_id, false),
        ("admin", 16, "member", CAROL, true),
        ("member", 0, "member", BOB, true),
    ] {
        let created =
            create_group_with_state(&mut observer, &creator, "移除权限", &[BOB, CAROL]).unwrap();
        let id = created.group.id;
        diesel::sql_query("UPDATE ab_im.chat_participants SET role=$4,admin_rights=$5 WHERE app_id=$1 AND chat_id=$2 AND user_id=$3")
            .bind::<BigInt,_>(creator.app_id).bind::<BigInt,_>(id).bind::<BigInt,_>(BOB)
            .bind::<Text,_>(role).bind::<BigInt,_>(rights).execute(&mut observer).unwrap();
        diesel::sql_query("UPDATE ab_im.chat_participants SET role=$4 WHERE app_id=$1 AND chat_id=$2 AND user_id=$3")
            .bind::<BigInt,_>(creator.app_id).bind::<BigInt,_>(id).bind::<BigInt,_>(CAROL)
            .bind::<Text,_>(subject_role).execute(&mut observer).unwrap();
        let before = super::group_state_footprint(&mut observer);
        let mut conn = connection();
        conn.batch_execute("SET ROLE ab_im_app").unwrap();
        // when
        let outcome = remove_group_member(&mut conn, &bob, id, target);
        // then
        if allowed {
            let updates = outcome.unwrap();
            assert_eq!(
                updates
                    .iter()
                    .filter(|entry| entry.entry.removed)
                    .map(|entry| entry.user_id)
                    .collect::<Vec<_>>(),
                [target]
            );
        } else {
            assert!(
                matches!(outcome,Err(GroupStorageError::Validation(reason)) if reason=="GROUP_REMOVE_FORBIDDEN"),
                "{role} / {rights} / {subject_role} / {target}"
            );
            assert_eq!(super::group_state_footprint(&mut observer), before);
        }
    }
    let group = create_group_with_state(&mut observer, &creator, "群主离开限制", &[BOB]).unwrap();
    observer.batch_execute("SET ROLE ab_im_app").unwrap();
    assert!(
        matches!(remove_group_member(&mut observer,&creator,group.group.id,creator.user_id),
        Err(GroupStorageError::Validation(reason)) if reason=="GROUP_REMOVE_FORBIDDEN")
    );
}

/// Inviting a previously removed member opens a fresh interval without synthesizing a chat message.
#[test]
fn should_restore_current_membership_by_invitation_at_the_same_message_position() {
    use mp_im::groups::remove_group_member;
    // given
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let creator = scope();
    let recipient = mp_kernel::im_session::AuthSessionScope {
        user_id: CAROL,
        ..creator.clone()
    };
    let original =
        create_group_with_state(&mut conn, &creator, "同位置重入", &[BOB, CAROL]).unwrap();
    let id = original.group.id;
    let gone = remove_group_member(&mut conn, &creator, id, CAROL).unwrap();
    let removal = gone.iter().find(|update| update.user_id == CAROL).unwrap();
    assert!(removal.entry.removed);

    // when
    let returned = invite_group_member(&mut conn, &creator, id, CAROL).unwrap();

    // then
    let current = read_group(&mut conn, &recipient, id).unwrap();
    assert_eq!((current.revision, current.member_revision), (0, 3));
    assert_eq!(current.members.len(), 3);
    let rejoin = returned
        .iter()
        .find(|update| update.user_id == CAROL)
        .unwrap();
    assert!(!rejoin.entry.removed);
    assert!(rejoin.entry.rev > removal.entry.rev);
    let AccountStateDifference::Page { entries, .. } =
        read_account_state(&mut conn, &recipient, removal.entry.seq, Some(50)).unwrap()
    else {
        panic!("expected account state after return");
    };
    assert_eq!(entries, [rejoin.entry.clone()]);
    let mut observer = connection();
    assert_eq!(
        diesel::sql_query(
            "SELECT count(*)::bigint AS value FROM ab_im.group_member_period
        WHERE app_id=$1 AND peer_type='chat' AND peer_id=$2 AND user_id=$3 AND joined_pts=0"
        )
        .bind::<BigInt, _>(creator.app_id)
        .bind::<BigInt, _>(id)
        .bind::<BigInt, _>(CAROL)
        .get_result::<super::Scalar>(&mut observer)
        .unwrap()
        .value,
        2
    );
}

/// A delayed retry of a committed removal must never remove the member's subsequent interval.
#[test]
fn should_replay_the_original_removal_without_ending_a_subsequent_membership() {
    use mp_im::groups::{remove_group_member_once, GroupStorageError};
    // given
    let mut conn = connection();
    let mut observer = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let creator = scope();
    let target = mp_kernel::im_session::AuthSessionScope {
        user_id: CAROL,
        ..creator.clone()
    };
    let original = create_group_with_state(&mut conn, &creator, "移除回执", &[BOB, CAROL]).unwrap();
    let id = original.group.id;
    let operation = uuid::Uuid::new_v4();
    let removed = remove_group_member_once(&mut conn, &creator, operation, id, CAROL).unwrap();
    assert!(removed.changed && !removed.replayed);
    assert_eq!(removed.member_revision, 2);
    assert!(removed
        .updates
        .iter()
        .any(|update| update.user_id == CAROL && update.entry.removed));
    invite_group_member(&mut conn, &creator, id, CAROL).unwrap();
    let before = super::group_state_footprint(&mut observer);
    let mut replacement = connection();
    replacement.batch_execute("SET ROLE ab_im_app").unwrap();
    let actor = mp_kernel::im_session::AuthSessionScope {
        device_id: creator.device_id + 1,
        auth_session_id: uuid::Uuid::new_v4(),
        ..creator.clone()
    };
    // when
    let replay = remove_group_member_once(&mut replacement, &actor, operation, id, CAROL).unwrap();
    // then
    assert!(replay.replayed && replay.changed);
    assert_eq!(replay.member_revision, 2);
    assert!(replay.updates.is_empty());
    assert_eq!(
        read_group(&mut replacement, &target, id)
            .unwrap()
            .member_revision,
        3
    );
    assert_eq!(super::group_state_footprint(&mut observer), before);
    assert!(
        matches!(mp_im::groups::invite_group_member_once(&mut replacement,&actor,operation,id,CAROL),
        Err(GroupStorageError::Validation(reason)) if reason=="GROUP_MEMBER_REQUEST_CONFLICT")
    );
}

/// The self-leave caller can recover its receipt only while its host identity remains active.
#[test]
fn should_recover_a_self_leave_receipt_without_restoring_membership_or_allowing_an_inactive_user() {
    use diesel::Connection;
    use mp_im::groups::{remove_group_member_once, GroupStorageError};

    // given
    let mut observer = connection();
    let creator = scope();
    let bob = mp_kernel::im_session::AuthSessionScope {
        user_id: BOB,
        ..creator.clone()
    };
    let id = create_group_with_state(&mut observer, &creator, "主动离群回执", &[BOB])
        .unwrap()
        .group
        .id;
    let operation = uuid::Uuid::new_v4();
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    remove_group_member_once(&mut conn, &bob, operation, id, BOB).unwrap();
    let before = super::group_state_footprint(&mut observer);

    // when
    let receipt = remove_group_member_once(&mut conn, &bob, operation, id, BOB).unwrap();

    // then
    assert!(receipt.replayed && receipt.changed);
    assert_eq!(receipt.member_revision, 2);
    assert!(receipt.updates.is_empty());
    assert!(matches!(
        read_group(&mut conn, &bob, id),
        Err(GroupStorageError::Validation(reason)) if reason == "GROUP_NOT_AVAILABLE"
    ));
    assert_eq!(super::group_state_footprint(&mut observer), before);

    let fixture = observer.transaction::<(), diesel::result::Error, _>(|tx| {
        diesel::sql_query(
            "UPDATE mp_auth.mp_user SET state='banned' WHERE id IN
             (SELECT mp_user_id FROM mp_im.user_map WHERE im_user_id=$1)",
        )
        .bind::<BigInt, _>(BOB)
        .execute(tx)?;
        tx.batch_execute("SET LOCAL ROLE ab_im_app")?;
        assert!(matches!(
            remove_group_member_once(tx, &bob, operation, id, BOB),
            Err(GroupStorageError::Validation(reason)) if reason == "GROUP_NOT_AVAILABLE"
        ));
        Err(diesel::result::Error::RollbackTransaction)
    });
    assert!(matches!(
        fixture,
        Err(diesel::result::Error::RollbackTransaction)
    ));
}

/// A late failure to store the removed member's state rolls back both the roster and stable receipt.
#[test]
fn should_roll_back_a_stable_removal_when_the_tombstone_cannot_be_saved() {
    use diesel::Connection;
    use mp_im::groups::{remove_group_member_once, GroupStorageError};

    // given
    let mut conn = connection();
    let creator = scope();
    let id = create_group_with_state(&mut conn, &creator, "移除状态回滚", &[BOB, CAROL])
        .unwrap()
        .group
        .id;
    let operation = uuid::Uuid::new_v4();
    let before = super::group_state_footprint(&mut conn);

    let fixture = conn.transaction::<(), diesel::result::Error, _>(|tx| {
        tx.batch_execute(&format!(
            "CREATE FUNCTION ab_im.reject_group_tombstone() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RAISE EXCEPTION 'fixture blocks roster tombstone'; END; $$;
             CREATE TRIGGER reject_group_tombstone BEFORE UPDATE ON ab_im.im_state_entries
             FOR EACH ROW WHEN (NEW.removed AND NEW.user_id = {CAROL} AND NEW.entity_key = 'chat:{id}')
             EXECUTE FUNCTION ab_im.reject_group_tombstone();
             SET LOCAL ROLE ab_im_app;"
        ))?;

        // when
        let outcome = remove_group_member_once(tx, &creator, operation, id, CAROL);

        // then
        assert!(matches!(outcome, Err(GroupStorageError::Database(_))));
        tx.batch_execute("RESET ROLE")?;
        assert_eq!(super::group_state_footprint(tx), before);
        let current = read_group(tx, &creator, id).unwrap();
        assert_eq!(current.member_revision, 1);
        assert!(current.members.iter().any(|member| member.user_id == CAROL));
        Err(diesel::result::Error::RollbackTransaction)
    });
    assert!(matches!(
        fixture,
        Err(diesel::result::Error::RollbackTransaction)
    ));
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let receipt = remove_group_member_once(&mut conn, &creator, operation, id, CAROL).unwrap();
    assert!(receipt.changed && !receipt.replayed);
    assert_eq!((receipt.member_revision, receipt.updates.len()), (2, 3));
}

/// A downgrade may restore the old check before removal receipts exist and preserves them otherwise.
#[test]
fn should_preserve_committed_removal_receipts_when_downgrading_the_operation_check() {
    use diesel::{result::DatabaseErrorKind, Connection};
    use mp_im::groups::remove_group_member_once;

    // given
    let mut conn = connection();
    let creator = scope();
    let id = create_group_with_state(&mut conn, &creator, "移除回执迁移", &[BOB])
        .unwrap()
        .group
        .id;
    let operation = uuid::Uuid::new_v4();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    remove_group_member_once(&mut conn, &creator, operation, id, BOB).unwrap();
    conn.batch_execute("RESET ROLE").unwrap();
    let before = super::group_state_footprint(&mut conn);
    let down = include_str!(
        "../../../../db/migrations/im/2026-12-03-000143_0143_im_group_member_removal_requests/down.sql"
    );

    // when
    let result = conn.transaction::<_, diesel::result::Error, _>(|tx| {
        // Re-create the migration's original receipt set without affecting other contracts.
        tx.batch_execute(
            "DELETE FROM ab_im.group_member_requests WHERE operation_kind IN ('promote','demote')",
        )?;
        tx.batch_execute(down)
    });

    // then
    assert!(matches!(
        result,
        Err(diesel::result::Error::DatabaseError(
            DatabaseErrorKind::CheckViolation,
            _
        ))
    ));
    assert_eq!(super::group_state_footprint(&mut conn), before);

    conn.test_transaction::<_, diesel::result::Error, _>(|tx| {
        // This fixture represents the 0142 era, when only invitation receipts existed.
        tx.batch_execute("DELETE FROM ab_im.group_member_requests WHERE operation_kind<>'invite'")?;
        tx.batch_execute(down)?;
        tx.batch_execute(include_str!(
            "../../../../db/migrations/im/2026-12-03-000143_0143_im_group_member_removal_requests/up.sql"
        ))
    });
    assert_eq!(super::group_state_footprint(&mut conn), before);
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let replay = remove_group_member_once(&mut conn, &creator, operation, id, BOB).unwrap();
    assert!(replay.replayed && replay.updates.is_empty());
}
