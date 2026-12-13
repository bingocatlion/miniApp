#![cfg(feature = "postgres")]
//! Explicit local PostgreSQL contract. MP_TEST_GROUP_DATABASE_URL must identify a disposable migrated fixture.

use diesel::sql_types::{BigInt, Text};
use diesel::{connection::SimpleConnection, Connection, PgConnection, RunQueryDsl};
use mp_im::{groups::create_group, protocol::auth_scope::AuthSessionScope};
use uuid::Uuid;

#[cfg(feature = "websocket")]
#[path = "group_creation_postgres_contract/rpc.rs"]
mod rpc_contract;

#[path = "group_creation_postgres_contract/membership.rs"]
mod membership_contract;

/// Reads one scalar without converting protocol IDs to a floating-point representation.
#[derive(diesel::QueryableByName)]
struct Scalar {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

/// The current view reflects later metadata and roles instead of replaying the initial creation receipt.
#[test]
fn should_read_current_group_metadata_and_member_roles_independently_of_the_creation_receipt() {
    use mp_im::groups::{create_group_once, read_group, CurrentGroupMember};
    // given
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let caller = scope();
    let operation = Uuid::new_v4();
    let created = create_group_once(
        &mut conn,
        &caller,
        operation,
        "初始群",
        &[9007199254740994, 9007199254740995],
    )
    .unwrap();
    mp_im::tenancy::run_for_tenant(&mut conn, caller.tenant_id, |tx| {
        diesel::sql_query("UPDATE ab_im.chats SET title='当前群',about='当前简介',revision=9007199254740993,member_revision=9007199254740994 WHERE app_id=$1 AND id=$2")
            .bind::<BigInt,_>(caller.app_id).bind::<BigInt,_>(created.group.id).execute(tx)?;
        diesel::sql_query("UPDATE ab_im.chat_participants SET role='admin',admin_rights=48,banned_rights=64 WHERE app_id=$1 AND chat_id=$2 AND user_id=9007199254740994")
            .bind::<BigInt,_>(caller.app_id).bind::<BigInt,_>(created.group.id).execute(tx)?;
        Ok::<_,diesel::result::Error>(())
    }).unwrap();
    let mut observer = connection();
    let before = group_state_footprint(&mut observer);
    // when
    let current = read_group(&mut conn, &caller, created.group.id).unwrap();
    // then
    assert_eq!(current.id, created.group.id);
    assert_eq!(current.title, "当前群");
    assert_eq!(current.about.as_deref(), Some("当前简介"));
    assert_eq!(current.creator_id, caller.user_id);
    assert_eq!(
        (current.revision, current.member_revision),
        (9007199254740993, 9007199254740994)
    );
    assert_eq!(
        current.members,
        vec![
            CurrentGroupMember {
                user_id: caller.user_id,
                role: "creator".into(),
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: Some(caller.user_id),
                joined_at_seconds: current.created_at_seconds,
            },
            CurrentGroupMember {
                user_id: 9007199254740994,
                role: "admin".into(),
                admin_rights: 48,
                banned_rights: 64,
                inviter_id: Some(caller.user_id),
                joined_at_seconds: current.created_at_seconds,
            },
            CurrentGroupMember {
                user_id: 9007199254740995,
                role: "member".into(),
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: Some(caller.user_id),
                joined_at_seconds: current.created_at_seconds,
            },
        ]
    );
    assert_eq!(
        group_state_footprint(&mut observer),
        before,
        "reads do not allocate account state"
    );
    let replay = create_group_once(
        &mut conn,
        &caller,
        operation,
        "初始群",
        &[9007199254740994, 9007199254740995],
    )
    .unwrap();
    assert_eq!(replay.group.title, "初始群");
    assert!(replay.updates.is_empty());
}

/// The current view requires both live membership records and the caller's current host visibility.
#[test]
fn should_hide_current_group_views_from_nonmembers_removed_members_and_inactive_host_users() {
    use mp_im::groups::{read_group, GroupStorageError};
    // given
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let caller = scope();
    let group = create_group(&mut conn, &caller, "当前资格", &[9007199254740994]).unwrap();
    conn.batch_execute("RESET ROLE").unwrap();
    let member = AuthSessionScope {
        user_id: 9007199254740994,
        ..caller.clone()
    };
    let stranger = AuthSessionScope {
        user_id: 9007199254740995,
        ..caller.clone()
    };
    let before = group_state_footprint(&mut conn);
    // when / then
    for scenario in [
        "nonmember",
        "missing participant",
        "ended membership",
        "inactive user",
        "deleted group",
    ] {
        let result = conn.transaction::<(),diesel::result::Error,_>(|tx| {
            match scenario {
                "missing participant" => { diesel::sql_query("DELETE FROM ab_im.chat_participants WHERE app_id=$1 AND chat_id=$2 AND user_id=$3")
                    .bind::<BigInt,_>(caller.app_id).bind::<BigInt,_>(group.id).bind::<BigInt,_>(member.user_id).execute(tx)?; },
                "ended membership" => { diesel::sql_query("UPDATE ab_im.group_member_period SET state='left',left_pts=1 WHERE app_id=$1 AND peer_type='chat' AND peer_id=$2 AND user_id=$3")
                    .bind::<BigInt,_>(caller.app_id).bind::<BigInt,_>(group.id).bind::<BigInt,_>(member.user_id).execute(tx)?; },
                "inactive user" => { diesel::sql_query("UPDATE mp_auth.mp_user SET state='banned' WHERE id IN (SELECT mp_user_id FROM mp_im.user_map WHERE im_user_id=$1)")
                    .bind::<BigInt,_>(member.user_id).execute(tx)?; },
                "deleted group" => { diesel::sql_query("UPDATE ab_im.chats SET deleted_at=now() WHERE app_id=$1 AND id=$2")
                    .bind::<BigInt,_>(caller.app_id).bind::<BigInt,_>(group.id).execute(tx)?; },
                "nonmember" => {},
                _ => unreachable!("known fixture scenario"),
            }
            tx.batch_execute("SET LOCAL ROLE ab_im_app")?;
            let actor = if scenario == "nonmember" { &stranger } else { &member };
            assert!(matches!(read_group(tx, actor, group.id), Err(GroupStorageError::Validation(reason)) if reason=="GROUP_NOT_AVAILABLE"), "{scenario}");
            Err(diesel::result::Error::RollbackTransaction)
        });
        assert!(matches!(
            result,
            Err(diesel::result::Error::RollbackTransaction)
        ));
        assert_eq!(
            group_state_footprint(&mut conn),
            before,
            "fixture rollback: {scenario}"
        );
    }
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    assert_eq!(
        read_group(&mut conn, &member, group.id)
            .unwrap()
            .members
            .len(),
        2
    );
}

/// Invalid and foreign read scopes never leak group data or leave a tenant pinned on a reused connection.
#[test]
fn should_reject_invalid_or_cross_tenant_group_read_scopes_without_leaking_connection_settings() {
    use mp_im::groups::{read_group, GroupStorageError};
    // given
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let base = scope();
    let group = create_group(&mut conn, &base, "读取范围", &[9007199254740994]).unwrap();
    let mut observer = connection();
    let before = group_state_footprint(&mut observer);
    let cases = [
        (
            AuthSessionScope {
                app_id: 0,
                ..base.clone()
            },
            group.id,
            "app_id must be positive",
        ),
        (
            AuthSessionScope {
                user_id: 0,
                ..base.clone()
            },
            group.id,
            "user_id must be positive",
        ),
        (
            AuthSessionScope {
                device_id: 0,
                ..base.clone()
            },
            group.id,
            "device_id must be positive",
        ),
        (
            AuthSessionScope {
                protocol_session_id: 0,
                ..base.clone()
            },
            group.id,
            "protocol_session_id must be positive",
        ),
        (
            AuthSessionScope {
                auth_session_id: Uuid::nil(),
                ..base.clone()
            },
            group.id,
            "auth_session_id must not be nil",
        ),
        (
            AuthSessionScope {
                tenant_id: Uuid::nil(),
                ..base.clone()
            },
            group.id,
            "tenant_id must not be nil",
        ),
        (
            AuthSessionScope {
                tenant_id: Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
                ..base.clone()
            },
            group.id,
            "IM app scope mismatch",
        ),
        (
            AuthSessionScope {
                app_id: 999,
                ..base.clone()
            },
            group.id,
            "app_id 999 is not bound to a tenant",
        ),
        (
            AuthSessionScope {
                app_id: 902,
                ..base.clone()
            },
            group.id,
            "GROUP_NOT_AVAILABLE",
        ),
        (base.clone(), 0, "GROUP_NOT_AVAILABLE"),
        (base.clone(), -1, "GROUP_NOT_AVAILABLE"),
        (base.clone(), i64::MAX, "GROUP_NOT_AVAILABLE"),
    ];
    // when / then
    for (actor, group_id, expected) in cases {
        assert!(
            matches!(read_group(&mut conn, &actor, group_id), Err(GroupStorageError::Validation(reason)) if reason==expected),
            "{expected}"
        );
        let hidden = diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.chats")
            .get_result::<Scalar>(&mut conn)
            .unwrap();
        assert_eq!(hidden.value, 0, "tenant GUC must be reset after {expected}");
        assert_eq!(group_state_footprint(&mut observer), before);
    }
    assert_eq!(read_group(&mut conn, &base, group.id).unwrap().id, group.id);
}

/// A retry after a lost confirmation and a changed device/auth session returns the original group only once.
#[test]
fn should_replay_the_same_group_creation_after_reconnect_without_allocating_more_member_state() {
    use mp_im::groups::create_group_once;
    let operation_id = Uuid::new_v4();
    let mut conn = connection();
    let caller = scope();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let created = create_group_once(
        &mut conn,
        &caller,
        operation_id,
        " 确认丢失后仍是同一个群 ",
        &[9007199254740995, 9007199254740994],
    )
    .unwrap();
    assert!(!created.replayed);
    assert_eq!(created.updates.len(), 3);
    conn.batch_execute("RESET ROLE").unwrap();
    let committed = group_state_footprint(&mut conn);
    drop(conn);
    let mut retry = connection();
    retry.batch_execute("SET ROLE ab_im_app").unwrap();
    let renewed = AuthSessionScope {
        device_id: 21,
        protocol_session_id: 22,
        auth_session_id: Uuid::new_v4(),
        ..caller
    };
    let replayed = create_group_once(
        &mut retry,
        &renewed,
        operation_id,
        "确认丢失后仍是同一个群",
        &[
            9007199254740994,
            9007199254740995,
            9007199254740994,
            renewed.user_id,
        ],
    )
    .unwrap();
    assert!(replayed.replayed);
    assert_eq!(replayed.group, created.group);
    assert!(
        replayed.updates.is_empty(),
        "must not replay stale initial role snapshots"
    );
    retry.batch_execute("RESET ROLE").unwrap();
    assert_eq!(group_state_footprint(&mut retry), committed);
    let rows=diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.group_create_requests WHERE tenant_id=$1::uuid AND app_id=901 AND creator_id=$2 AND operation_id=$3::uuid AND group_id=$4")
        .bind::<Text,_>(renewed.tenant_id.to_string()).bind::<BigInt,_>(renewed.user_id).bind::<Text,_>(operation_id.to_string()).bind::<BigInt,_>(created.group.id)
        .get_result::<Scalar>(&mut retry).unwrap().value;
    assert_eq!(rows, 1);
}

/// A stable operation ID cannot silently authorize a different title or normalized roster.
#[test]
fn should_reject_reusing_a_group_operation_for_different_content_without_mutating_committed_state()
{
    use mp_im::groups::{create_group_once, GroupStorageError};
    let mut conn = connection();
    let caller = scope();
    let operation = Uuid::new_v4();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    create_group_once(
        &mut conn,
        &caller,
        operation,
        "操作内容固定",
        &[9007199254740994, 9007199254740995],
    )
    .unwrap();
    conn.batch_execute("RESET ROLE").unwrap();
    let before = group_state_footprint(&mut conn);
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    for (title, members) in [
        ("不能换成另一个群", vec![9007199254740994, 9007199254740995]),
        ("操作内容固定", vec![9007199254740994]),
    ] {
        let result = create_group_once(&mut conn, &caller, operation, title, &members);
        assert!(
            matches!(&result,Err(GroupStorageError::Validation(reason)) if reason=="GROUP_CREATE_REQUEST_CONFLICT"),
            "{result:?}"
        );
    }
    conn.batch_execute("RESET ROLE").unwrap();
    assert_eq!(group_state_footprint(&mut conn), before);
}

/// An empty operation identity is rejected as a controlled input error before any group or state is allocated.
#[test]
fn should_reject_a_nil_group_operation_id_without_persisting_a_group_or_receipt() {
    use mp_im::groups::{create_group_once, GroupStorageError};
    let mut conn = connection();
    let before = group_state_footprint(&mut conn);
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let result = create_group_once(
        &mut conn,
        &scope(),
        Uuid::nil(),
        "没有稳定操作标识",
        &[9007199254740994],
    );
    assert!(
        matches!(&result,Err(GroupStorageError::Validation(reason)) if reason=="GROUP_CREATE_OPERATION_INVALID"),
        "{result:?}"
    );
    conn.batch_execute("RESET ROLE").unwrap();
    assert_eq!(group_state_footprint(&mut conn), before);
}

/// A committed operation does not exempt a retry from the current gateway scope's structural validation.
#[test]
fn should_validate_the_current_gateway_scope_before_replaying_a_committed_group_operation() {
    use mp_im::groups::{create_group_once, GroupStorageError};
    let mut conn = connection();
    let caller = scope();
    let operation = Uuid::new_v4();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    create_group_once(
        &mut conn,
        &caller,
        operation,
        "有效会话才能重放",
        &[9007199254740994],
    )
    .unwrap();
    for invalid in [
        AuthSessionScope {
            device_id: 0,
            ..caller.clone()
        },
        AuthSessionScope {
            protocol_session_id: 0,
            ..caller.clone()
        },
        AuthSessionScope {
            auth_session_id: Uuid::nil(),
            ..caller.clone()
        },
    ] {
        let result = create_group_once(
            &mut conn,
            &invalid,
            operation,
            "有效会话才能重放",
            &[9007199254740994],
        );
        assert!(
            matches!(&result, Err(GroupStorageError::Validation(_))),
            "{result:?}"
        );
    }
}

/// A stored receipt cannot resurrect access after the caller or the group loses current eligibility.
#[test]
fn should_recheck_current_creator_and_group_membership_before_replaying_a_group_creation() {
    use mp_im::groups::{create_group_once, GroupStorageError};
    let mut conn = connection();
    let caller = scope();
    let operation = Uuid::new_v4();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let created = create_group_once(
        &mut conn,
        &caller,
        operation,
        "重放也检查当前群资格",
        &[9007199254740994],
    )
    .unwrap();
    conn.batch_execute("RESET ROLE").unwrap();
    let before = group_state_footprint(&mut conn);
    for mutation in [
        format!("UPDATE mp_auth.mp_user SET state='banned' WHERE id IN (SELECT mp_user_id FROM mp_im.user_map WHERE im_user_id={})",caller.user_id),
        format!("DELETE FROM ab_im.chat_participants WHERE app_id=901 AND chat_id={} AND user_id={}",created.group.id,caller.user_id),
        format!("UPDATE ab_im.chats SET deleted_at=now() WHERE id={}",created.group.id),
        format!("UPDATE ab_im.group_member_period SET state='left',left_pts=0 WHERE app_id=901 AND peer_type='chat' AND peer_id={} AND user_id={}",created.group.id,caller.user_id),
    ] {
        conn.test_transaction::<_,diesel::result::Error,_>(|tx| {
            tx.batch_execute(&mutation)?;
            tx.batch_execute("SET LOCAL ROLE ab_im_app")?;
            let result=create_group_once(tx,&caller,operation,"重放也检查当前群资格",&[9007199254740994]);
            assert!(matches!(&result,Err(GroupStorageError::Validation(reason)) if reason=="GROUP_NOT_AVAILABLE"),"{mutation}: {result:?}");
            Ok(())
        });
        assert_eq!(group_state_footprint(&mut conn),before);
    }
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let restored = create_group_once(
        &mut conn,
        &caller,
        operation,
        "重放也检查当前群资格",
        &[9007199254740994],
    )
    .unwrap();
    assert!(restored.replayed);
    assert_eq!(restored.group.id, created.group.id);
    assert!(restored.updates.is_empty());
}

/// Concurrent retries of the same stable operation both succeed but create and notify only once.
#[test]
fn should_serialize_the_same_group_operation_across_concurrent_device_sessions() {
    use mp_im::groups::{create_group_once, create_group_with_state};
    use std::sync::{Arc, Barrier};
    let caller = scope();
    let operation = Uuid::new_v4();
    let mut observer = connection();
    observer.batch_execute("SET ROLE ab_im_app").unwrap();
    create_group_with_state(
        &mut observer,
        &caller,
        "并发重试的前置状态",
        &[9007199254740994, 9007199254740995],
    )
    .unwrap();
    observer.batch_execute("RESET ROLE").unwrap();
    let counters="SELECT user_id,seq,entries::bigint AS entries FROM ab_im.im_state_counters WHERE app_id=901 AND user_id IN (9007199254740993,9007199254740994,9007199254740995) ORDER BY user_id";
    let before = diesel::sql_query(counters)
        .load::<StateCounter>(&mut observer)
        .unwrap();
    observer.batch_execute("CREATE FUNCTION ab_im.group_request_fixture_pause() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(0.3); RETURN NEW; END $$;
        CREATE TRIGGER group_request_fixture_pause BEFORE INSERT ON ab_im.group_create_requests FOR EACH ROW EXECUTE FUNCTION ab_im.group_request_fixture_pause();").unwrap();
    let mut connections = [connection(), connection()];
    for conn in &mut connections {
        conn.batch_execute(
            "SET ROLE ab_im_app; SET statement_timeout='5s'; SET lock_timeout='3s';",
        )
        .unwrap();
    }
    let barrier = Arc::new(Barrier::new(2));
    let workers: Vec<_> = connections
        .into_iter()
        .enumerate()
        .map(|(index, mut conn)| {
            let barrier = Arc::clone(&barrier);
            let caller = caller.clone();
            std::thread::spawn(move || {
                let actor = AuthSessionScope {
                    device_id: 11 + index as i64,
                    protocol_session_id: 31 + index as i64,
                    auth_session_id: Uuid::new_v4(),
                    ..caller
                };
                barrier.wait();
                create_group_once(
                    &mut conn,
                    &actor,
                    operation,
                    "并发同一个建群操作",
                    &[9007199254740995, 9007199254740994],
                )
            })
        })
        .collect();
    let results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    observer.batch_execute("DROP TRIGGER group_request_fixture_pause ON ab_im.group_create_requests; DROP FUNCTION ab_im.group_request_fixture_pause();").unwrap();
    let receipts: Vec<_> = results
        .into_iter()
        .map(|result| result.expect("each retry must receive a stable successful receipt"))
        .collect();
    assert_eq!(receipts[0].group, receipts[1].group);
    assert_eq!(
        receipts.iter().filter(|receipt| receipt.replayed).count(),
        1
    );
    let mut notifications = [receipts[0].updates.len(), receipts[1].updates.len()];
    notifications.sort();
    assert_eq!(notifications, [0, 3]);
    let after = diesel::sql_query(counters)
        .load::<StateCounter>(&mut observer)
        .unwrap();
    for (previous, current) in before.iter().zip(after) {
        assert_eq!(current.user_id, previous.user_id);
        assert_eq!(current.seq, previous.seq + 1);
        assert_eq!(current.entries, previous.entries + 1);
    }
    let rows=diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.group_create_requests WHERE operation_id=$1::uuid")
        .bind::<Text,_>(operation.to_string()).get_result::<Scalar>(&mut observer).unwrap().value;
    assert_eq!(rows, 1);
}

/// A late receipt/state write or COMMIT failure leaves the operation available for a clean retry.
#[test]
fn should_roll_back_group_state_and_operation_receipt_together_and_allow_retry_after_a_failed_commit(
) {
    use mp_im::groups::{create_group_once, GroupStorageError};
    let mut conn = connection();
    for (table, timing) in [
        ("group_create_requests", "BEFORE INSERT"),
        ("group_create_requests", "AFTER INSERT"),
        ("im_state_entries", "BEFORE INSERT"),
    ] {
        let operation = Uuid::new_v4();
        let before = group_state_footprint(&mut conn);
        conn.batch_execute("CREATE FUNCTION ab_im.group_operation_fixture_reject() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'GROUP_OPERATION_FIXTURE_REJECTED'; RETURN NEW; END $$;").unwrap();
        let trigger = if timing.starts_with("AFTER") {
            format!("CREATE CONSTRAINT TRIGGER group_operation_fixture_failure {timing} ON ab_im.{table} DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION ab_im.group_operation_fixture_reject();")
        } else {
            format!("CREATE TRIGGER group_operation_fixture_failure {timing} ON ab_im.{table} FOR EACH ROW EXECUTE FUNCTION ab_im.group_operation_fixture_reject();")
        };
        conn.batch_execute(&trigger).unwrap();
        conn.batch_execute("SET ROLE ab_im_app").unwrap();
        let result = create_group_once(
            &mut conn,
            &scope(),
            operation,
            "失败后可重试相同操作",
            &[9007199254740994, 9007199254740995],
        );
        conn.batch_execute(&format!("RESET ROLE; DROP TRIGGER group_operation_fixture_failure ON ab_im.{table}; DROP FUNCTION ab_im.group_operation_fixture_reject();")).unwrap();
        assert!(
            matches!(&result,Err(GroupStorageError::Database(diesel::result::Error::DatabaseError(_,info))) if info.message()=="GROUP_OPERATION_FIXTURE_REJECTED"),
            "{table} {timing}: {result:?}"
        );
        assert_eq!(group_state_footprint(&mut conn), before);
        conn.batch_execute("SET ROLE ab_im_app").unwrap();
        let retry = create_group_once(
            &mut conn,
            &scope(),
            operation,
            "失败后可重试相同操作",
            &[9007199254740994, 9007199254740995],
        )
        .unwrap();
        assert!(!retry.replayed);
        assert_eq!(retry.updates.len(), 3);
        conn.batch_execute("RESET ROLE").unwrap();
    }
}

/// Identical client UUIDs belong to each authenticated creator/app/tenant, including the same creator in two apps.
#[test]
fn should_keep_identical_group_operation_ids_independent_across_creators_apps_and_tenants() {
    use mp_im::groups::create_group_once;
    let mut conn = connection();
    let caller = scope();
    let operation = Uuid::new_v4();
    conn.batch_execute("INSERT INTO ab_im.tenant_app_id_mappings(tenant_id,app_id,ab_app_id,environment) VALUES
        ('11111111-1111-4111-8111-111111111111',904,'33333333-3333-4333-8333-333333333333','sandbox'),
        ('11111111-1111-4111-8111-111111111111',905,'44444444-4444-4444-8444-444444444444','sandbox'),
        ('22222222-2222-4222-8222-222222222222',906,'55555555-5555-4555-8555-555555555555','sandbox');
        SET ROLE ab_im_app;").unwrap();
    let scopes = [
        caller.clone(),
        AuthSessionScope {
            user_id: 9007199254740994,
            ..caller.clone()
        },
        AuthSessionScope {
            app_id: 904,
            ..caller.clone()
        },
        AuthSessionScope {
            app_id: 905,
            user_id: 9007199254740996,
            ..caller.clone()
        },
        AuthSessionScope {
            tenant_id: Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
            app_id: 906,
            user_id: 9007199254740997,
            ..caller.clone()
        },
    ];
    let mut group_ids = std::collections::BTreeSet::new();
    for actor in scopes {
        let created =
            create_group_once(&mut conn, &actor, operation, "作用域内独立操作", &[]).unwrap();
        assert!(!created.replayed);
        assert_eq!(created.group.members, vec![actor.user_id]);
        assert_eq!(created.updates.len(), 1);
        assert!(group_ids.insert(created.group.id));
        let replay =
            create_group_once(&mut conn, &actor, operation, "作用域内独立操作", &[]).unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.group, created.group);
        assert!(replay.updates.is_empty());
        let outside =
            diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.group_create_requests")
                .get_result::<Scalar>(&mut conn)
                .unwrap()
                .value;
        assert_eq!(
            outside, 0,
            "new operation table must be tenant-isolated outside a scoped transaction"
        );
    }
    conn.batch_execute("RESET ROLE").unwrap();
    let count=diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.group_create_requests WHERE operation_id=$1::uuid")
        .bind::<Text,_>(operation.to_string()).get_result::<Scalar>(&mut conn).unwrap().value;
    assert_eq!(count, 5);
}

/// An enclosing transaction can abort the complete receipt and release its operation lock for another connection.
#[test]
fn should_abort_an_outer_group_operation_transaction_and_release_its_key_for_another_connection() {
    use mp_im::groups::{create_group_once, GroupStorageError};
    let mut conn = connection();
    let operation = Uuid::new_v4();
    let before = group_state_footprint(&mut conn);
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let result = conn.transaction::<(), GroupStorageError, _>(|tx| {
        let receipt = create_group_once(
            tx,
            &scope(),
            operation,
            "外层回滚释放稳定操作",
            &[9007199254740994],
        )?;
        assert!(!receipt.replayed);
        assert_eq!(receipt.updates.len(), 2);
        Err(GroupStorageError::Validation(
            "OUTER_OPERATION_ABORTED".into(),
        ))
    });
    assert!(
        matches!(result,Err(GroupStorageError::Validation(reason)) if reason=="OUTER_OPERATION_ABORTED")
    );
    conn.batch_execute("RESET ROLE").unwrap();
    assert_eq!(group_state_footprint(&mut conn), before);
    let mut retry = connection();
    retry
        .batch_execute("SET ROLE ab_im_app; SET lock_timeout='2s';")
        .unwrap();
    let receipt = create_group_once(
        &mut retry,
        &scope(),
        operation,
        "外层回滚释放稳定操作",
        &[9007199254740994],
    )
    .unwrap();
    assert!(!receipt.replayed);
    assert_eq!(receipt.updates.len(), 2);
}

/// The database rejects a cross-app group reference and the new migration can remove only its own objects.
#[test]
fn should_enforce_group_receipt_scope_in_the_database_and_reverse_its_schema_without_touching_group_tables(
) {
    use mp_im::groups::create_group_once;
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let created = create_group_once(
        &mut conn,
        &scope(),
        Uuid::new_v4(),
        "数据库范围与可逆迁移",
        &[],
    )
    .unwrap();
    conn.batch_execute("RESET ROLE").unwrap();
    let before = group_state_footprint(&mut conn);
    conn.test_transaction::<_,diesel::result::Error,_>(|tx| {
        let wrong=diesel::sql_query("INSERT INTO ab_im.group_create_requests(tenant_id,app_id,creator_id,operation_id,group_id,title,member_ids)
            VALUES ('11111111-1111-4111-8111-111111111111',902,9007199254740993,$1::uuid,$2,'wrong-app',ARRAY[9007199254740993]::bigint[])")
            .bind::<Text,_>(Uuid::new_v4().to_string()).bind::<BigInt,_>(created.group.id).execute(tx);
        assert!(matches!(wrong,Err(diesel::result::Error::DatabaseError(diesel::result::DatabaseErrorKind::ForeignKeyViolation,_))));
        Ok(())
    });
    assert_eq!(group_state_footprint(&mut conn), before);
    conn.test_transaction::<_,diesel::result::Error,_>(|tx| {
        // Simulate the schema before any canonical group messages, without affecting other fixtures.
        tx.batch_execute("DELETE FROM ab_im.im_envelope_dedup WHERE conversation_id LIKE 'chat:%';
                          DELETE FROM ab_im.im_dialogs WHERE conversation_id LIKE 'chat:%';
                          DELETE FROM ab_im.im_messages WHERE group_pts IS NOT NULL;
                          DELETE FROM ab_im.im_conversations WHERE kind=2;")?;
        tx.batch_execute(include_str!("../../../db/migrations/im/2026-12-03-000145_0145_im_plain_group_envelope/down.sql"))?;
        // The later migrations reference the scoped group index introduced by 0140.
        tx.batch_execute(include_str!("../../../db/migrations/im/2026-12-03-000141_0141_im_group_member_requests/down.sql"))?;
        tx.batch_execute(include_str!("../../../db/migrations/im/2026-12-03-000140_0140_im_group_create_requests/down.sql"))?;
        let absent=diesel::sql_query("SELECT (CASE WHEN to_regclass('ab_im.group_create_requests') IS NULL AND to_regclass('ab_im.uq_chats_group_create_scope') IS NULL
            AND to_regclass('ab_im.chats') IS NOT NULL AND to_regclass('ab_im.chat_participants') IS NOT NULL AND to_regclass('ab_im.im_state_entries') IS NOT NULL THEN 1 ELSE 0 END)::bigint AS value")
            .get_result::<Scalar>(tx)?.value;
        assert_eq!(absent,1);
        Ok(())
    });
    assert_eq!(
        group_state_footprint(&mut conn),
        before,
        "transactional DDL rollback must restore receipts and their exact prior state"
    );
}

/// Captures committed state values as well as row counts, so counter changes cannot hide behind rollback.
#[derive(diesel::QueryableByName)]
struct Footprint {
    #[diesel(sql_type = Text)]
    value: String,
}

/// Reads a deterministic fixture fingerprint without inspecting any real account or external database.
fn group_state_footprint(conn: &mut PgConnection) -> String {
    diesel::sql_query("SELECT jsonb_build_object(
        'chats',(SELECT count(*) FROM ab_im.chats),
        'members',(SELECT count(*) FROM ab_im.chat_participants),
        'periods',(SELECT count(*) FROM ab_im.group_member_period),
        'requests',(SELECT md5(coalesce(string_agg(row_to_json(r)::text,',' ORDER BY tenant_id,app_id,creator_id,operation_id),'')) FROM ab_im.group_create_requests r),
        'member_requests',(SELECT md5(coalesce(string_agg(row_to_json(r)::text,',' ORDER BY tenant_id,app_id,actor_id,operation_id),'')) FROM ab_im.group_member_requests r),
        'counters',(SELECT jsonb_agg(to_jsonb(c) ORDER BY tenant_id,app_id,user_id) FROM ab_im.im_state_counters c),
        'entries',(SELECT md5(coalesce(string_agg(row_to_json(e)::text,',' ORDER BY tenant_id,app_id,user_id,entity_key),'')) FROM ab_im.im_state_entries e)
        )::text AS value")
        .get_result::<Footprint>(conn).unwrap().value
}

/// Compares full-width heads and exact retained-entity counts before and after a group mutation.
#[derive(Debug, diesel::QueryableByName)]
struct StateCounter {
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = BigInt)]
    entries: i64,
}

/// Existing independent account SEQs advance once, without touching message PTS or other app partitions.
#[test]
fn should_preserve_existing_full_width_state_heads_and_isolate_nonmembers_during_group_creation() {
    use im_protocol::protocol::{chat, messages_chat_full, MessagesChatFull};
    use mp_im::{
        envelope::sync::{read_account_state, AccountStateDifference},
        groups::create_group_with_state,
    };
    use prost::Message;
    let mut conn = connection();
    let mut creator = scope();
    creator.user_id = 9007199254740995;
    conn.batch_execute(
        "INSERT INTO ab_im.im_state_counters AS c (tenant_id,app_id,user_id,seq,entries)
        SELECT '11111111-1111-4111-8111-111111111111'::uuid,901,u,4294967297,0
        FROM unnest(ARRAY[9007199254740993,9007199254740994,9007199254740995]::bigint[]) u
        ON CONFLICT (tenant_id,app_id,user_id) DO UPDATE SET seq=c.seq+4294967297;",
    )
    .unwrap();
    let counters = "SELECT user_id,seq,entries::bigint AS entries FROM ab_im.im_state_counters WHERE tenant_id='11111111-1111-4111-8111-111111111111' AND app_id=901 ORDER BY user_id";
    let before = diesel::sql_query(counters)
        .load::<StateCounter>(&mut conn)
        .unwrap();
    assert_eq!(before.len(), 3);
    let message_positions = "SELECT jsonb_build_object(
        'heads',(SELECT jsonb_agg(to_jsonb(c) ORDER BY partition_key) FROM ab_im.pts_counters c),
        'pts',(SELECT count(*) FROM ab_im.pts_messages),
        'qts',(SELECT count(*) FROM ab_im.im_qts_entries))::text AS value";
    let before_message_positions = diesel::sql_query(message_positions)
        .get_result::<Footprint>(&mut conn)
        .unwrap()
        .value;
    let state_others = diesel::sql_query("SELECT coalesce(jsonb_agg(to_jsonb(c) ORDER BY tenant_id,app_id,user_id),'[]')::text AS value FROM ab_im.im_state_counters c WHERE app_id<>901 OR user_id NOT IN (9007199254740993,9007199254740994,9007199254740995)")
        .get_result::<Footprint>(&mut conn).unwrap().value;
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let group = create_group_with_state(
        &mut conn,
        &creator,
        "已有状态后的群",
        &[9007199254740994, 9007199254740993],
    )
    .unwrap();
    for (previous, update) in before.iter().zip(&group.updates) {
        assert_eq!(update.user_id, previous.user_id);
        assert_eq!(update.entry.seq, previous.seq + 1);
        let value = MessagesChatFull::decode(update.entry.data.as_deref().unwrap()).unwrap();
        let Some(messages_chat_full::Kind::MessagesChatFull(value)) = value.kind else {
            panic!("expected group snapshot");
        };
        let Some(chat::Kind::Chat(metadata)) = &value.chats[0].kind else {
            panic!("expected group metadata");
        };
        assert_eq!(metadata.creator, Some(update.user_id == creator.user_id));
        let recipient = AuthSessionScope {
            user_id: update.user_id,
            ..creator.clone()
        };
        let AccountStateDifference::Page {
            entries,
            covered_seq,
            head_seq,
            has_more,
        } = read_account_state(&mut conn, &recipient, previous.seq, None).unwrap()
        else {
            panic!("expected incremental state page");
        };
        assert_eq!(entries, vec![update.entry.clone()]);
        assert_eq!(
            (covered_seq, head_seq, has_more),
            (previous.seq + 1, previous.seq + 1, false)
        );
    }
    for outsider in [
        AuthSessionScope {
            user_id: 9007199254740996,
            ..creator.clone()
        },
        AuthSessionScope {
            app_id: 902,
            user_id: 9007199254740996,
            ..creator.clone()
        },
        AuthSessionScope {
            tenant_id: Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
            app_id: 903,
            user_id: 9007199254740997,
            ..creator.clone()
        },
    ] {
        let AccountStateDifference::Page {
            entries, head_seq, ..
        } = read_account_state(&mut conn, &outsider, 0, None).unwrap()
        else {
            panic!("expected empty outsider state");
        };
        assert!(entries.is_empty());
        assert_eq!(head_seq, 0);
    }
    conn.batch_execute("RESET ROLE").unwrap();
    let after = diesel::sql_query(counters)
        .load::<StateCounter>(&mut conn)
        .unwrap();
    for (previous, current) in before.iter().zip(after) {
        assert_eq!(current.user_id, previous.user_id);
        assert_eq!(current.seq, previous.seq + 1);
        assert_eq!(current.entries, previous.entries + 1);
        let retained = diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.im_state_entries WHERE app_id=901 AND user_id=$1")
            .bind::<BigInt,_>(current.user_id).get_result::<Scalar>(&mut conn).unwrap().value;
        assert_eq!(current.entries, retained);
    }
    let after_others = diesel::sql_query("SELECT coalesce(jsonb_agg(to_jsonb(c) ORDER BY tenant_id,app_id,user_id),'[]')::text AS value FROM ab_im.im_state_counters c WHERE app_id<>901 OR user_id NOT IN (9007199254740993,9007199254740994,9007199254740995)")
        .get_result::<Footprint>(&mut conn).unwrap().value;
    assert_eq!(after_others, state_others);
    let after_message_positions = diesel::sql_query(message_positions)
        .get_result::<Footprint>(&mut conn)
        .unwrap()
        .value;
    assert_eq!(
        after_message_positions, before_message_positions,
        "group metadata must not allocate message PTS or QTS"
    );
}

/// Later recipient failures, including deferred final constraints, roll metadata and all SEQs back together.
#[test]
fn should_roll_back_group_and_all_recipient_states_when_any_state_write_or_final_commit_fails() {
    use mp_im::groups::{create_group_with_state, GroupStorageError};
    let mut conn = connection();
    for (table, timing) in [
        ("im_state_counters", "BEFORE INSERT OR UPDATE"),
        ("im_state_entries", "BEFORE INSERT"),
        ("im_state_entries", "AFTER INSERT"),
        ("group_member_period", "AFTER INSERT"),
    ] {
        let before = group_state_footprint(&mut conn);
        conn.batch_execute("CREATE FUNCTION ab_im.group_state_fixture_reject() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN IF NEW.app_id=901 AND NEW.user_id=9007199254740994 THEN
                RAISE EXCEPTION 'GROUP_STATE_FIXTURE_REJECTED';
            END IF; RETURN NEW; END $$;").unwrap();
        let trigger = if timing.starts_with("AFTER") {
            format!("CREATE CONSTRAINT TRIGGER group_state_fixture_failure {timing} ON ab_im.{table} DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION ab_im.group_state_fixture_reject();")
        } else {
            format!("CREATE TRIGGER group_state_fixture_failure {timing} ON ab_im.{table} FOR EACH ROW EXECUTE FUNCTION ab_im.group_state_fixture_reject();")
        };
        conn.batch_execute(&trigger).unwrap();
        conn.batch_execute("SET ROLE ab_im_app").unwrap();
        let result = create_group_with_state(
            &mut conn,
            &scope(),
            "状态提交失败不能留下群",
            &[9007199254740994, 9007199254740995],
        );
        conn.batch_execute(&format!("RESET ROLE; DROP TRIGGER group_state_fixture_failure ON ab_im.{table}; DROP FUNCTION ab_im.group_state_fixture_reject();")).unwrap();
        assert!(
            matches!(result,Err(GroupStorageError::Database(diesel::result::Error::DatabaseError(_,ref info))) if info.message()=="GROUP_STATE_FIXTURE_REJECTED"),
            "{table} {timing}: {result:?}"
        );
        assert_eq!(group_state_footprint(&mut conn), before, "{table} {timing}");
    }
}

/// Returning pending updates from a savepoint does not commit them ahead of the caller's outer transaction.
#[test]
fn should_roll_back_pending_group_snapshots_when_the_callers_outer_transaction_aborts() {
    use mp_im::groups::{create_group_with_state, GroupStorageError};
    let mut conn = connection();
    let before = group_state_footprint(&mut conn);
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let result=conn.transaction::<(),GroupStorageError,_>(|tx| {
        let created=create_group_with_state(tx,&scope(),"外层仍拥有最终提交",&[9007199254740994,9007199254740995])?;
        assert_eq!(created.updates.len(),3);
        let entries=diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.im_state_entries WHERE app_id=901 AND entity_key=$1")
            .bind::<Text,_>(&created.updates[0].entry.entity_key).get_result::<Scalar>(tx)?.value;
        assert_eq!(entries,3);
        Err(GroupStorageError::Validation("OUTER_TRANSACTION_ABORTED".into()))
    });
    assert!(
        matches!(result,Err(GroupStorageError::Validation(reason)) if reason=="OUTER_TRANSACTION_ABORTED")
    );
    conn.batch_execute("RESET ROLE").unwrap();
    assert_eq!(group_state_footprint(&mut conn), before);
}

/// Concurrent creators sharing a roster receive distinct groups and gap-free per-account state allocations.
#[test]
fn should_serialize_concurrent_group_state_allocations_in_normalized_member_order() {
    use mp_im::groups::create_group_with_state;
    use std::sync::{Arc, Barrier};
    let mut observer = connection();
    observer.batch_execute("SET ROLE ab_im_app").unwrap();
    create_group_with_state(
        &mut observer,
        &scope(),
        "并发前已存在的群状态",
        &[9007199254740994, 9007199254740995],
    )
    .unwrap();
    observer.batch_execute("RESET ROLE").unwrap();
    let counters="SELECT user_id,seq,entries::bigint AS entries FROM ab_im.im_state_counters WHERE app_id=901 AND user_id IN (9007199254740993,9007199254740994,9007199254740995) ORDER BY user_id";
    let before = diesel::sql_query(counters)
        .load::<StateCounter>(&mut observer)
        .unwrap();
    assert_eq!(before.len(), 3);
    let mut connections = [connection(), connection()];
    for conn in &mut connections {
        conn.batch_execute(
            "SET ROLE ab_im_app; SET statement_timeout='5s'; SET lock_timeout='3s';",
        )
        .unwrap();
    }
    let barrier = Arc::new(Barrier::new(2));
    let workers: Vec<_> = connections
        .into_iter()
        .enumerate()
        .map(|(index, mut conn)| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let creator = AuthSessionScope {
                    user_id: 9007199254740993 + index as i64 * 2,
                    ..scope()
                };
                barrier.wait();
                create_group_with_state(
                    &mut conn,
                    &creator,
                    "同时创建的群",
                    &[9007199254740995, 9007199254740994, 9007199254740993],
                )
            })
        })
        .collect();
    let created: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap().unwrap())
        .collect();
    assert_ne!(created[0].group.id, created[1].group.id);
    let after = diesel::sql_query(counters)
        .load::<StateCounter>(&mut observer)
        .unwrap();
    for (index, (previous, current)) in before.iter().zip(after).enumerate() {
        assert_eq!(current.user_id, previous.user_id);
        assert_eq!(current.seq, previous.seq + 2);
        assert_eq!(current.entries, previous.entries + 2);
        let mut assigned = [
            created[0].updates[index].entry.seq,
            created[1].updates[index].entry.seq,
        ];
        assigned.sort();
        assert_eq!(assigned, [previous.seq + 1, previous.seq + 2]);
    }
}

/// Reusing a connection preserves each application's and tenant's independent group state partition.
#[test]
fn should_write_initial_group_states_in_only_the_authenticated_app_and_tenant_on_connection_reuse()
{
    use mp_im::{
        envelope::sync::{read_account_state, AccountStateDifference},
        groups::create_group_with_state,
    };
    let mut conn = connection();
    let first = scope();
    for reader in [
        first.clone(),
        AuthSessionScope {
            app_id: 902,
            user_id: 9007199254740996,
            ..first.clone()
        },
        AuthSessionScope {
            tenant_id: Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
            app_id: 903,
            user_id: 9007199254740997,
            ..first.clone()
        },
    ] {
        conn.batch_execute("SET ROLE ab_im_app").unwrap();
        let created = create_group_with_state(&mut conn, &reader, "独立范围的群状态", &[]).unwrap();
        assert_eq!(created.group.members, vec![reader.user_id]);
        assert_eq!(created.updates.len(), 1);
        let update = &created.updates[0];
        assert_eq!(
            (update.app_id, update.user_id),
            (reader.app_id, reader.user_id)
        );
        let AccountStateDifference::Page {
            entries, head_seq, ..
        } = read_account_state(&mut conn, &reader, update.entry.seq - 1, None).unwrap()
        else {
            panic!("expected scoped group state");
        };
        assert_eq!(entries, vec![update.entry.clone()]);
        assert_eq!(head_seq, update.entry.seq);
        let outside=diesel::sql_query("SELECT ((SELECT count(*) FROM ab_im.chats)+(SELECT count(*) FROM ab_im.im_state_entries)+(SELECT count(*) FROM ab_im.im_state_counters))::bigint AS value")
            .get_result::<Scalar>(&mut conn).unwrap().value;
        assert_eq!(
            outside, 0,
            "tenant GUC must not escape the group transaction"
        );
        conn.batch_execute("RESET ROLE").unwrap();
        let matched=diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.im_state_entries WHERE tenant_id=$1::uuid AND app_id=$2 AND user_id=$3 AND entity_key=$4")
            .bind::<Text,_>(reader.tenant_id.to_string()).bind::<BigInt,_>(reader.app_id).bind::<BigInt,_>(reader.user_id).bind::<Text,_>(&update.entry.entity_key)
            .get_result::<Scalar>(&mut conn).unwrap().value;
        assert_eq!(matched, 1);
        let all = diesel::sql_query(
            "SELECT count(*)::bigint AS value FROM ab_im.im_state_entries WHERE entity_key=$1",
        )
        .bind::<Text, _>(&update.entry.entity_key)
        .get_result::<Scalar>(&mut conn)
        .unwrap()
        .value;
        assert_eq!(all, 1);
    }
}

/// Opens only the explicitly configured local disposable contract database.
fn connection() -> PgConnection {
    let url = std::env::var("MP_TEST_GROUP_DATABASE_URL")
        .expect("explicit disposable group fixture URL required");
    assert!(
        url.contains("@127.0.0.1:") && url.contains("/web_im_group_"),
        "contract requires a disposable loopback group database"
    );
    PgConnection::establish(&url).expect("connect to disposable PostgreSQL fixture")
}

/// Identifies one app and three public IM users from the fixture rather than a global/default application.
fn scope() -> AuthSessionScope {
    AuthSessionScope {
        tenant_id: Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap(),
        app_id: 901,
        user_id: 9007199254740993,
        device_id: 11,
        protocol_session_id: 12,
        auth_session_id: Uuid::new_v4(),
    }
}

/// All three members recover the same committed group and roster through the actual SEQ reader.
#[test]
fn should_commit_recipient_specific_group_snapshots_in_the_same_transaction_as_creation() {
    use im_protocol::protocol::{
        chat, chat_full, chat_participant, chat_participants, messages_chat_full, MessagesChatFull,
    };
    use mp_im::{
        envelope::sync::{read_account_state, AccountStateDifference},
        groups::create_group_with_state,
    };
    use prost::Message;

    let mut conn = connection();
    let caller = scope();
    let members = [caller.user_id, 9007199254740994, 9007199254740995];
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let created = create_group_with_state(
        &mut conn,
        &caller,
        " 离线可恢复的群 ",
        &[members[2], members[1], members[1]],
    )
    .unwrap();
    assert_eq!(created.group.members, members);
    assert_eq!(created.updates.len(), 3);
    for (user_id, update) in members.into_iter().zip(&created.updates) {
        assert_eq!((update.app_id, update.user_id), (caller.app_id, user_id));
        assert_eq!(
            update.entry.entity_key,
            format!("chat:{}", created.group.id)
        );
        assert_eq!(update.entry.rev, 1);
        assert!(!update.entry.removed);
        assert!(update.entry.seq > 0);
        let reader = AuthSessionScope {
            user_id,
            ..caller.clone()
        };
        let AccountStateDifference::Page {
            entries,
            covered_seq,
            head_seq,
            has_more,
        } = read_account_state(&mut conn, &reader, update.entry.seq - 1, Some(10)).unwrap()
        else {
            panic!("expected state page");
        };
        assert_eq!(entries, vec![update.entry.clone()]);
        assert_eq!(
            (covered_seq, head_seq, has_more),
            (update.entry.seq, update.entry.seq, false)
        );
        let value = MessagesChatFull::decode(update.entry.data.as_deref().unwrap()).unwrap();
        let Some(messages_chat_full::Kind::MessagesChatFull(value)) = value.kind else {
            panic!("expected full group snapshot");
        };
        assert!(value.users.is_empty());
        assert_eq!(value.chats.len(), 1);
        let Some(chat::Kind::Chat(metadata)) = &value.chats[0].kind else {
            panic!("expected group metadata");
        };
        assert_eq!(
            (
                metadata.id,
                metadata.app_id,
                metadata.title.as_str(),
                metadata.participants_count,
                metadata.version
            ),
            (
                created.group.id,
                Some(caller.app_id),
                "离线可恢复的群",
                3,
                1
            )
        );
        assert_eq!(metadata.creator, Some(user_id == caller.user_id));
        assert!(metadata.date > 0);
        let Some(chat_full::Kind::ChatFull(full)) = value.full_chat.unwrap().kind else {
            panic!("expected full group");
        };
        assert_eq!(full.id, created.group.id);
        let Some(chat_participants::Kind::ChatParticipants(roster)) =
            full.participants.unwrap().kind
        else {
            panic!("expected roster");
        };
        assert_eq!((roster.chat_id, roster.version), (created.group.id, 1));
        let roles: Vec<_> = roster
            .participants
            .into_iter()
            .map(|member| match member.kind.unwrap() {
                chat_participant::Kind::ChatParticipantCreator(creator) => {
                    (creator.user_id, "creator")
                }
                chat_participant::Kind::ChatParticipant(member) => {
                    assert_eq!(member.inviter_id, caller.user_id);
                    assert!(member.date > 0);
                    (member.user_id, "member")
                }
                other => panic!("unexpected initial role: {other:?}"),
            })
            .collect();
        assert_eq!(
            roles,
            vec![
                (members[0], "creator"),
                (members[1], "member"),
                (members[2], "member")
            ]
        );
    }
    conn.batch_execute("RESET ROLE").unwrap();
    let key = format!("chat:{}", created.group.id);
    let count = diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.im_state_entries WHERE tenant_id=$1::uuid AND app_id=901 AND entity_key=$2")
        .bind::<Text,_>(caller.tenant_id.to_string()).bind::<Text,_>(&key).get_result::<Scalar>(&mut conn).unwrap();
    assert_eq!(count.value, 3);
}

#[test]
fn should_commit_the_group_creator_deduplicated_roster_and_membership_periods_in_one_tenant_transaction(
) {
    // given
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let scope = scope();
    // when
    let group = create_group(
        &mut conn,
        &scope,
        "  三人讨论组  ",
        &[
            9007199254740995,
            9007199254740994,
            9007199254740994,
            scope.user_id,
        ],
    )
    .unwrap();
    // then
    assert_eq!(group.title, "三人讨论组");
    assert_eq!(
        group.members,
        vec![9007199254740993, 9007199254740994, 9007199254740995]
    );
    conn.batch_execute("RESET ROLE").unwrap();
    let count = diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.chats WHERE id=$1 AND tenant_id=$2::uuid AND app_id=901 AND participant_count=3 AND member_revision=1 AND creator_id=9007199254740993")
        .bind::<BigInt,_>(group.id).bind::<Text,_>(scope.tenant_id.to_string()).get_result::<Scalar>(&mut conn).unwrap();
    assert_eq!(count.value, 1);
    let creators=diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.chat_participants WHERE chat_id=$1 AND app_id=901 AND role='creator' AND user_id=9007199254740993")
        .bind::<BigInt,_>(group.id).get_result::<Scalar>(&mut conn).unwrap();
    assert_eq!(creators.value, 1);
    let periods=diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.group_member_period WHERE peer_id=$1 AND app_id=901 AND peer_type='chat' AND joined_pts=0 AND state='joined'")
        .bind::<BigInt,_>(group.id).get_result::<Scalar>(&mut conn).unwrap();
    assert_eq!(periods.value, 3);
}

/// Every initial member must be active and visible in the authenticated application.
#[test]
fn should_reject_invisible_initial_members_without_persisting_partial_group_rows() {
    // given
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    // when / then: other app, other tenant, banned and unknown subjects share the same rejection.
    for member in [
        9007199254740996,
        9007199254740997,
        9007199254740998,
        9007199254741999,
    ] {
        let result = create_group(&mut conn, &scope(), "不可见成员不应创建", &[member]);
        assert!(
            matches!(result, Err(mp_im::groups::GroupStorageError::Validation(reason)) if reason == "GROUP_MEMBER_NOT_AVAILABLE")
        );
    }
    conn.batch_execute("RESET ROLE").unwrap();
    let rows = diesel::sql_query(
        "SELECT count(*)::bigint AS value FROM ab_im.chats WHERE title='不可见成员不应创建'",
    )
    .get_result::<Scalar>(&mut conn)
    .unwrap();
    assert_eq!(rows.value, 0);
}

/// The Unicode title bound applies before storage and rejects empty, overlong and non-storable input.
#[test]
fn should_reject_invalid_group_titles_without_writing_group_metadata() {
    let mut conn = connection();
    let before = diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.chats")
        .get_result::<Scalar>(&mut conn)
        .unwrap()
        .value;
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    for title in [
        String::new(),
        " \n\t ".into(),
        "界".repeat(256),
        "bad\0title".into(),
    ] {
        let result = create_group(&mut conn, &scope(), &title, &[9007199254740994]);
        assert!(
            matches!(result,Err(mp_im::groups::GroupStorageError::Validation(reason)) if reason=="GROUP_TITLE_INVALID")
        );
    }
    conn.batch_execute("RESET ROLE").unwrap();
    let after = diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.chats")
        .get_result::<Scalar>(&mut conn)
        .unwrap()
        .value;
    assert_eq!(after, before);
}

/// Basic groups never store invalid user IDs or exceed the 200-person normalized roster bound.
#[test]
fn should_reject_invalid_or_over_capacity_rosters_before_persisting_a_group() {
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    for members in [vec![0], vec![-1], (1..=200).collect::<Vec<i64>>()] {
        let result = create_group(&mut conn, &scope(), "非法成员列表不应创建", &members);
        assert!(
            matches!(result,Err(mp_im::groups::GroupStorageError::Validation(reason)) if reason=="GROUP_MEMBERS_INVALID")
        );
    }
    conn.batch_execute("RESET ROLE").unwrap();
    let rows = diesel::sql_query(
        "SELECT count(*)::bigint AS value FROM ab_im.chats WHERE title='非法成员列表不应创建'",
    )
    .get_result::<Scalar>(&mut conn)
    .unwrap();
    assert_eq!(rows.value, 0);
}

/// A deferred failure at COMMIT must remove all three already-written group projections.
#[test]
fn should_roll_back_metadata_roster_and_periods_when_the_final_commit_is_rejected() {
    let mut conn = connection();
    let count_sql="SELECT ((SELECT count(*) FROM ab_im.chats)+(SELECT count(*) FROM ab_im.chat_participants)+(SELECT count(*) FROM ab_im.group_member_period))::bigint AS value";
    let before = diesel::sql_query(count_sql)
        .get_result::<Scalar>(&mut conn)
        .unwrap()
        .value;
    conn.batch_execute("CREATE FUNCTION ab_im.group_fixture_reject_commit() RETURNS trigger LANGUAGE plpgsql AS $$
      BEGIN
        IF EXISTS(SELECT 1 FROM ab_im.chats WHERE id=NEW.peer_id AND title='提交必须整体回滚') THEN
          RAISE EXCEPTION 'GROUP_FIXTURE_COMMIT_REJECTED';
        END IF;
        RETURN NEW;
      END $$;
      CREATE CONSTRAINT TRIGGER group_fixture_commit_failure AFTER INSERT ON ab_im.group_member_period
        DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION ab_im.group_fixture_reject_commit();
      SET ROLE ab_im_app;").unwrap();
    // when: every insert succeeds, but the transaction itself cannot commit.
    let result = create_group(
        &mut conn,
        &scope(),
        "提交必须整体回滚",
        &[9007199254740994, 9007199254740995],
    );
    conn.batch_execute(
        "RESET ROLE;
      DROP TRIGGER group_fixture_commit_failure ON ab_im.group_member_period;
      DROP FUNCTION ab_im.group_fixture_reject_commit();",
    )
    .unwrap();
    // then: report the original failure, with no partial metadata, members or intervals left behind.
    assert!(
        matches!(result,Err(mp_im::groups::GroupStorageError::Database(diesel::result::Error::DatabaseError(_,ref info))) if info.message()=="GROUP_FIXTURE_COMMIT_REJECTED")
    );
    let after = diesel::sql_query(count_sql)
        .get_result::<Scalar>(&mut conn)
        .unwrap()
        .value;
    assert_eq!(after, before);
}

/// The caller and app must come from a valid matching scope, even when the invitees themselves are valid.
#[test]
fn should_reject_mismatched_scope_or_invisible_creator_without_leaking_the_tenant_setting() {
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let base = scope();
    for (changed, expected) in [
        (
            AuthSessionScope {
                tenant_id: Uuid::nil(),
                ..base.clone()
            },
            "tenant_id must not be nil",
        ),
        (
            AuthSessionScope {
                tenant_id: Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
                ..base.clone()
            },
            "IM app scope mismatch",
        ),
        (
            AuthSessionScope {
                app_id: 999,
                ..base.clone()
            },
            "app_id 999 is not bound to a tenant",
        ),
        (
            AuthSessionScope {
                app_id: 0,
                ..base.clone()
            },
            "app_id must be positive",
        ),
        (
            AuthSessionScope {
                user_id: 9007199254740996,
                ..base.clone()
            },
            "GROUP_MEMBER_NOT_AVAILABLE",
        ),
    ] {
        let result = create_group(
            &mut conn,
            &changed,
            "作用域非法不应创建",
            &[9007199254740994],
        );
        assert!(
            matches!(result,Err(mp_im::groups::GroupStorageError::Validation(reason)) if reason==expected)
        );
    }
    let hidden = diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.chats")
        .get_result::<Scalar>(&mut conn)
        .unwrap();
    assert_eq!(
        hidden.value, 0,
        "transaction-local scope must not survive a rejected operation"
    );
    conn.batch_execute("RESET ROLE").unwrap();
    let rows = diesel::sql_query(
        "SELECT count(*)::bigint AS value FROM ab_im.chats WHERE title='作用域非法不应创建'",
    )
    .get_result::<Scalar>(&mut conn)
    .unwrap();
    assert_eq!(rows.value, 0);
}

/// The upper bounds accept 255 Unicode characters and exactly 200 distinct members including the creator.
#[test]
fn should_accept_the_full_unicode_title_and_normalized_basic_group_capacity() {
    let mut conn = connection();
    conn.batch_execute("INSERT INTO mp_auth.mp_user(tenant_id,user_ref,source,host_app_id,host_user_id,nickname)
      SELECT '11111111-1111-4111-8111-111111111111','capacity_user_'||n,'host',
        '33333333-3333-4333-8333-333333333333','capacity_subject_'||n,'Capacity fixture'
      FROM generate_series(1,199) n;
      INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id)
      SELECT id,tenant_id,10000+substring(user_ref FROM 15)::bigint FROM mp_auth.mp_user WHERE user_ref LIKE 'capacity_user_%';
      SET ROLE ab_im_app;").unwrap();
    let members = (10001..10200)
        .chain([10001, scope().user_id])
        .collect::<Vec<_>>();
    let title = "界".repeat(255);
    let group = create_group(&mut conn, &scope(), &title, &members).unwrap();
    assert_eq!(group.title, title);
    assert_eq!(group.members.len(), 200);
    assert_eq!(group.members.last(), Some(&scope().user_id));
    conn.batch_execute("RESET ROLE").unwrap();
    let counts=diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.chat_participants WHERE chat_id=$1 AND app_id=901")
      .bind::<BigInt,_>(group.id).get_result::<Scalar>(&mut conn).unwrap();
    assert_eq!(counts.value, 200);
}

/// Each failed insert is reported without leaving any earlier projection from that operation behind.
#[test]
fn should_roll_back_the_whole_group_when_any_of_its_three_storage_writes_fails() {
    let mut conn = connection();
    let count_sql="SELECT ((SELECT count(*) FROM ab_im.chats)+(SELECT count(*) FROM ab_im.chat_participants)+(SELECT count(*) FROM ab_im.group_member_period))::bigint AS value";
    let before = diesel::sql_query(count_sql)
        .get_result::<Scalar>(&mut conn)
        .unwrap()
        .value;
    conn.batch_execute(
        "CREATE FUNCTION ab_im.group_fixture_reject_row() RETURNS trigger LANGUAGE plpgsql AS $$
      BEGIN RAISE EXCEPTION 'GROUP_FIXTURE_ROW_REJECTED'; RETURN NEW; END $$;",
    )
    .unwrap();
    for table in ["chats", "chat_participants", "group_member_period"] {
        conn.batch_execute(&format!(
            "CREATE TRIGGER group_fixture_row_failure BEFORE INSERT ON ab_im.{table}
          FOR EACH ROW EXECUTE FUNCTION ab_im.group_fixture_reject_row(); SET ROLE ab_im_app;"
        ))
        .unwrap();
        let result = create_group(
            &mut conn,
            &scope(),
            "任一行失败必须整体回滚",
            &[9007199254740994, 9007199254740995],
        );
        conn.batch_execute(&format!(
            "RESET ROLE; DROP TRIGGER group_fixture_row_failure ON ab_im.{table};"
        ))
        .unwrap();
        assert!(
            matches!(result,Err(mp_im::groups::GroupStorageError::Database(diesel::result::Error::DatabaseError(_,ref info))) if info.message()=="GROUP_FIXTURE_ROW_REJECTED")
        );
        assert_eq!(
            diesel::sql_query(count_sql)
                .get_result::<Scalar>(&mut conn)
                .unwrap()
                .value,
            before
        );
    }
    conn.batch_execute("DROP FUNCTION ab_im.group_fixture_reject_row()")
        .unwrap();
}

/// One reused SQL connection can create independent groups in different apps and tenants without retaining a scope.
#[test]
fn should_create_independent_app_scoped_groups_when_reusing_a_connection_across_tenants() {
    let mut conn = connection();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let first = scope();
    let second = AuthSessionScope {
        app_id: 902,
        user_id: 9007199254740996,
        ..first.clone()
    };
    let third = AuthSessionScope {
        tenant_id: Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
        app_id: 903,
        user_id: 9007199254740997,
        ..first.clone()
    };
    let a = create_group(&mut conn, &first, "连接复用的隔离群", &[9007199254740994]).unwrap();
    let b = create_group(&mut conn, &second, "连接复用的隔离群", &[]).unwrap();
    let c = create_group(&mut conn, &third, "连接复用的隔离群", &[]).unwrap();
    assert_ne!(a.id, b.id);
    assert_ne!(b.id, c.id);
    assert_ne!(a.id, c.id);
    assert_eq!(a.members, vec![9007199254740993, 9007199254740994]);
    assert_eq!(b.members, vec![9007199254740996]);
    assert_eq!(c.members, vec![9007199254740997]);
    assert_eq!(
        diesel::sql_query("SELECT count(*)::bigint AS value FROM ab_im.chats")
            .get_result::<Scalar>(&mut conn)
            .unwrap()
            .value,
        0
    );
    conn.batch_execute("RESET ROLE").unwrap();
    let correct = diesel::sql_query(
        "SELECT count(*)::bigint AS value FROM ab_im.chats WHERE title='连接复用的隔离群' AND
       ((app_id IN (901,902) AND tenant_id='11111111-1111-4111-8111-111111111111') OR
        (app_id=903 AND tenant_id='22222222-2222-4222-8222-222222222222'))",
    )
    .get_result::<Scalar>(&mut conn)
    .unwrap();
    assert_eq!(correct.value, 3);
}
