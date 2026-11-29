#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[path = "support/wire2_socket.rs"]
#[allow(dead_code)]
mod wire2_socket;

#[path = "message_envelope_sync_postgres_test/standalone.rs"]
mod standalone;

use std::sync::{Arc, Barrier};

use diesel::connection::SimpleConnection;
use diesel::{Connection, PgConnection};
use im_protocol::protocol::{uk_update, SyncState, UkUpdate, UpdateNewMessageCtor};
use mp_server::repository::diesel_impl::envelope_difference::{
    read_envelope_difference, EnvelopeDifferenceLimits, EnvelopeDifferenceRead, EnvelopePositions,
    EnvelopeQueue,
};
use mp_server::repository::diesel_impl::envelope_sync::{
    begin_envelope_sync, has_sync_baseline, read_account_pts, read_account_state,
    record_sync_baseline, AccountPtsDifference, AccountStateDifference, InitialSyncPositions,
};
use mp_server::repository::{AuthSessionScope, RepositoryError};
use mp_server::updates::config::UpdatesConfig;
use mp_server::updates::types::UpdatePartitionKey;
use prost::Message;
use uuid::Uuid;

/// Seeds the same account and device positions through separate tenant and host partitions.
fn first_sync_fixture(label: &str, device_id: i64) -> (String, Uuid, Uuid) {
    let url = pg_test_db::fresh_database_url(label);
    let mut conn = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let foreign = Uuid::now_v7();
    let high = 1_i64 << 32;
    let [pts_key, other_user_pts, other_host_pts, foreign_pts] =
        [(7, 10), (7, 20), (9, 10), (8, 10)]
            .map(|(app_id, user_id)| UpdatePartitionKey::User { app_id, user_id }.to_db_key());
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
          ('{tenant}', 'Inbox', 'inbox.example'), ('{foreign}', 'Other', 'other.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 7, mp_platform.uuid_v7(), 'sandbox'),
                ('{tenant}', 9, mp_platform.uuid_v7(), 'sandbox'),
                ('{foreign}', 8, mp_platform.uuid_v7(), 'sandbox');
         INSERT INTO ab_im.im_state_counters (tenant_id, app_id, user_id, seq)
         VALUES ('{tenant}', 7, 10, {high} + 28), ('{tenant}', 7, 20, 3),
                ('{tenant}', 9, 10, 5), ('{foreign}', 8, 10, 7);
         INSERT INTO ab_im.pts_counters (partition_key, counter_value)
         VALUES ('{pts_key}', {high} + 33), ('{other_user_pts}', 3),
                ('{other_host_pts}', 5), ('{foreign_pts}', 7);
         INSERT INTO ab_im.im_device_qts (tenant_id, app_id, user_id, device_id, last_qts, acked_qts)
         VALUES ('{tenant}', 7, 10, {device_id}, {high} + 24, {high} + 17),
                ('{tenant}', 7, 20, {device_id}, 3, 2),
                ('{tenant}', 9, 10, {device_id}, 5, 4),
                ('{foreign}', 8, 10, {device_id}, 7, 6);
         INSERT INTO ab_im.im_qts_entries
             (tenant_id, app_id, user_id, device_id, qts, kind, gap, date_ms, expires_at)
         VALUES ('{tenant}', 7, 10, {device_id}, {high} + 18, 3, decode('0801', 'hex'), 101, now() + interval '1 day'),
                ('{tenant}', 7, 10, {device_id}, {high} + 20, 3, decode('0802', 'hex'), 102, now() + interval '1 day');"
    ))
    .unwrap();
    (url, tenant, foreign)
}

/// Exercises PTS bounds, interval continuity and authorization under the real IM database role.
#[test]
fn account_pts_difference_pages_wide_positions_and_detects_missing_history() {
    use diesel::sql_types::{BigInt, Binary, Integer, Nullable, Text, Uuid as SqlUuid};
    use diesel::RunQueryDsl;

    let (url, tenant_id, foreign_tenant) = first_sync_fixture("envelope_account_pts", 11);
    let mut conn = PgConnection::establish(&url).unwrap();
    let scope = AuthSessionScope {
        tenant_id,
        app_id: 7,
        user_id: 10,
        device_id: 11,
        protocol_session_id: 20,
        auth_session_id: Uuid::now_v7(),
    };
    let high = 1_i64 << 32;
    let partition = UpdatePartitionKey::User {
        app_id: scope.app_id,
        user_id: scope.user_id,
    }
    .to_db_key();
    let update = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
            pts_count: 2,
            ..Default::default()
        })),
    };
    let bytes = update.encode_to_vec();
    for (app_id, user_id, pts, width) in [
        (7_i64, 10_i64, high + 31, Some(2)),
        (7, 10, high + 32, None),
        (7, 10, high + 33, Some(1)),
        (7, 10, high + 34, Some(1)),
        (7, 20, high + 29, Some(1)),
        (9, 10, high + 30, Some(1)),
    ] {
        diesel::sql_query(
            "INSERT INTO ab_im.pts_messages
                (partition_key, app_id, user_id, tenant_id, pts, pts_count, message_data, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, 1)",
        )
        .bind::<Text, _>(&partition)
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(user_id)
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<BigInt, _>(pts)
        .bind::<Nullable<Integer>, _>(width)
        .bind::<Binary, _>(&bytes)
        .execute(&mut conn)
        .unwrap();
    }
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let config = UpdatesConfig {
        get_difference_page_size: 1,
        ..Default::default()
    };
    let head_pts = high + 33;
    assert_eq!(
        read_account_pts(&mut conn, &scope, high + 30, None, &config).unwrap(),
        AccountPtsDifference::Page {
            updates: vec![update.clone()],
            covered_pts: high + 31,
            head_pts,
            has_more: true,
        }
    );
    assert_eq!(
        read_account_pts(&mut conn, &scope, high + 31, Some(2), &config).unwrap(),
        AccountPtsDifference::Page {
            updates: vec![update.clone(), update],
            covered_pts: head_pts,
            head_pts,
            has_more: false,
        }
    );
    assert_eq!(
        read_account_pts(&mut conn, &scope, head_pts, Some(0), &config).unwrap(),
        AccountPtsDifference::Page {
            updates: vec![],
            covered_pts: head_pts,
            head_pts,
            has_more: false,
        }
    );
    for (after_pts, limit, expected) in [
        (head_pts + 1, None, "SYNC_POSITION_AHEAD"),
        (-1, None, "PERSISTENT_TIMESTAMP_INVALID"),
        (head_pts, Some(-1), "LIMIT_INVALID"),
    ] {
        assert!(matches!(
            read_account_pts(&mut conn, &scope, after_pts, limit, &config),
            Err(RepositoryError::Validation(reason)) if reason == expected
        ));
    }
    assert!(matches!(
        read_account_pts(
            &mut conn,
            &AuthSessionScope { tenant_id: foreign_tenant, ..scope.clone() },
            high + 29,
            None,
            &config,
        ),
        Err(RepositoryError::Validation(reason)) if reason == "IM app scope mismatch"
    ));
    assert_eq!(
        read_account_pts(
            &mut conn,
            &scope,
            head_pts - config.max_pts_gap - 1,
            None,
            &config
        )
        .unwrap(),
        AccountPtsDifference::TooLong { head_pts }
    );
    assert_eq!(
        read_account_pts(&mut conn, &scope, high + 28, Some(3), &config).unwrap(),
        AccountPtsDifference::TooLong { head_pts }
    );
    conn.batch_execute("RESET ROLE").unwrap();
    diesel::sql_query("DELETE FROM ab_im.pts_messages WHERE partition_key = $1 AND pts = $2")
        .bind::<Text, _>(&partition)
        .bind::<BigInt, _>(high + 32)
        .execute(&mut conn)
        .unwrap();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    assert_eq!(
        read_account_pts(&mut conn, &scope, high + 29, Some(1), &config).unwrap(),
        AccountPtsDifference::TooLong { head_pts }
    );
    conn.batch_execute("RESET ROLE").unwrap();
    diesel::sql_query("DELETE FROM ab_im.pts_messages WHERE partition_key = $1 AND pts = $2")
        .bind::<Text, _>(&partition)
        .bind::<BigInt, _>(head_pts)
        .execute(&mut conn)
        .unwrap();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    for after_pts in [high + 29, high + 31] {
        assert_eq!(
            read_account_pts(&mut conn, &scope, after_pts, Some(2), &config).unwrap(),
            AccountPtsDifference::TooLong { head_pts }
        );
    }
}

/// Exercises all three queues and the recovery outcomes with one authorized PostgreSQL reader.
#[test]
fn envelope_difference_combines_bounded_pages_and_prioritizes_recovery() {
    let (url, tenant_id, _) = first_sync_fixture("envelope_difference_page", 11);
    let mut conn = PgConnection::establish(&url).unwrap();
    let high = 1_i64 << 32;
    let partition = UpdatePartitionKey::User {
        app_id: 7,
        user_id: 10,
    }
    .to_db_key();
    conn.batch_execute(&format!(
        "INSERT INTO ab_im.pts_messages
            (partition_key, tenant_id, app_id, user_id, pts, pts_count, message_data, created_at)
         VALUES ('{partition}', '{tenant_id}', 7, 10, {high} + 32, 1, ''::bytea, 1),
                ('{partition}', '{tenant_id}', 7, 10, {high} + 33, 1, ''::bytea, 1);
         INSERT INTO ab_im.im_state_entries (tenant_id, app_id, user_id, entity_key, seq, removed, rev)
         VALUES ('{tenant_id}', 7, 10, 'dialog:1', {high} + 27, false, 1),
                ('{tenant_id}', 7, 10, 'dialog:2', {high} + 28, true, 2);
         SET ROLE ab_im_app;"
    )).unwrap();
    let scope = AuthSessionScope {
        tenant_id,
        app_id: 7,
        user_id: 10,
        device_id: 11,
        protocol_session_id: 20,
        auth_session_id: Uuid::now_v7(),
    };
    let config = UpdatesConfig::default();
    let limits = EnvelopeDifferenceLimits {
        pts: Some(1),
        seq: Some(1),
        qts: Some(1),
    };
    let from = SyncState {
        pts: high + 31,
        seq: high + 26,
        qts: high + 17,
        date: 1,
    };
    assert!(matches!(
        read_envelope_difference(
            &mut conn, &scope, &SyncState { date: -1, ..from.clone() }, limits, &config,
        ),
        Err(RepositoryError::Validation(reason)) if reason == "PERSISTENT_TIMESTAMP_INVALID"
    ));
    assert!(matches!(
        read_envelope_difference(
            &mut conn, &scope, &from, EnvelopeDifferenceLimits { qts: Some(-1), ..limits }, &config,
        ),
        Err(RepositoryError::Validation(reason)) if reason == "LIMIT_INVALID"
    ));
    let read = |conn: &mut PgConnection, scope: &AuthSessionScope, from: &SyncState| {
        read_envelope_difference(conn, scope, from, limits, &config).unwrap()
    };
    assert_eq!(
        read(&mut conn, &scope, &from),
        EnvelopeDifferenceRead::BaselineRequired
    );
    assert!(
        begin_envelope_sync(&mut conn, &scope)
            .unwrap()
            .established_baseline
    );
    let new_login = AuthSessionScope {
        auth_session_id: Uuid::now_v7(),
        ..scope.clone()
    };
    assert_eq!(
        read(&mut conn, &new_login, &from),
        EnvelopeDifferenceRead::BaselineRequired
    );
    let resumed = AuthSessionScope {
        protocol_session_id: 21,
        ..scope
    };
    let mut next = from.clone();
    for (pts, seq, qts, entry_qts, more) in [
        (high + 32, high + 27, high + 18, high + 18, true),
        (high + 33, high + 28, high + 24, high + 20, false),
    ] {
        let EnvelopeDifferenceRead::Page {
            positions,
            pts_updates,
            state_entries,
            inbox_entries,
            has_more,
        } = read(&mut conn, &resumed, &next)
        else {
            panic!("expected a difference page");
        };
        assert_eq!(positions, EnvelopePositions { pts, seq, qts });
        assert_eq!(pts_updates.len(), 1);
        assert_eq!(
            state_entries
                .iter()
                .map(|entry| entry.seq)
                .collect::<Vec<_>>(),
            [seq]
        );
        assert_eq!(
            inbox_entries
                .iter()
                .map(|entry| entry.qts)
                .collect::<Vec<_>>(),
            [entry_qts]
        );
        assert_eq!(has_more, more);
        next = SyncState {
            pts,
            seq,
            qts,
            date: from.date,
        };
    }
    assert_eq!(
        read(&mut conn, &resumed, &next),
        EnvelopeDifferenceRead::Page {
            positions: EnvelopePositions {
                pts: next.pts,
                seq: next.seq,
                qts: next.qts
            },
            pts_updates: vec![],
            state_entries: vec![],
            inbox_entries: vec![],
            has_more: false,
        }
    );
    for (pts, seq, qts, queue, server) in [
        (
            high + 34,
            high + 29,
            high + 25,
            EnvelopeQueue::Pts,
            high + 33,
        ),
        (
            high + 33,
            high + 29,
            high + 25,
            EnvelopeQueue::Seq,
            high + 28,
        ),
        (
            high + 33,
            high + 28,
            high + 25,
            EnvelopeQueue::Qts,
            high + 24,
        ),
    ] {
        let request = SyncState {
            pts,
            seq,
            qts,
            date: from.date,
        };
        assert_eq!(
            read(&mut conn, &resumed, &request),
            EnvelopeDifferenceRead::Ahead {
                queue,
                client: server + 1,
                server
            },
        );
    }
    conn.batch_execute(&format!(
        "RESET ROLE;
         UPDATE ab_im.im_state_counters SET seq_floor = {high} + 27
         WHERE tenant_id = '{tenant_id}' AND app_id = 7 AND user_id = 10;
         UPDATE ab_im.pts_messages SET message_data = decode('ff', 'hex')
         WHERE partition_key = '{partition}' AND pts = {high} + 32;
         SET ROLE ab_im_app;"
    ))
    .unwrap();
    let recovered = EnvelopePositions {
        pts: high + 33,
        seq: high + 28,
        qts: high + 17,
    };
    assert_eq!(
        read(&mut conn, &resumed, &from),
        EnvelopeDifferenceRead::TooLong {
            positions: recovered,
            queue: EnvelopeQueue::Seq
        },
    );
    conn.batch_execute(&format!(
        "RESET ROLE;
         DELETE FROM ab_im.pts_messages WHERE partition_key = '{partition}' AND pts = {high} + 32;
         SET ROLE ab_im_app;"
    ))
    .unwrap();
    assert_eq!(
        read(
            &mut conn,
            &resumed,
            &SyncState {
                seq: high + 27,
                ..from
            }
        ),
        EnvelopeDifferenceRead::TooLong {
            positions: recovered,
            queue: EnvelopeQueue::Pts
        },
    );
}

/// First sync reports the full-width device and account cursors in their authorized scopes.
#[test]
fn first_sync_returns_wide_positions_in_scope() {
    let (url, tenant, foreign) = first_sync_fixture("envelope_initial_positions", 11);
    let mut conn = PgConnection::establish(&url).unwrap();
    conn.batch_execute("SET ROLE ab_im_app").unwrap();
    let high = 1_i64 << 32;
    let identity = AuthSessionScope {
        tenant_id: tenant,
        app_id: 7,
        user_id: 10,
        device_id: 11,
        protocol_session_id: 20,
        auth_session_id: Uuid::now_v7(),
    };
    assert_eq!(
        begin_envelope_sync(&mut conn, &identity).unwrap(),
        InitialSyncPositions {
            pts: high + 33,
            seq: high + 28,
            acked_qts: high + 17,
            established_baseline: true,
        },
    );

    let resumed = AuthSessionScope {
        protocol_session_id: 21,
        ..identity.clone()
    };
    assert!(has_sync_baseline(&mut conn, &resumed).unwrap());
    assert_eq!(
        begin_envelope_sync(&mut conn, &resumed).unwrap(),
        InitialSyncPositions {
            pts: high + 33,
            seq: high + 28,
            acked_qts: high + 17,
            established_baseline: false,
        },
    );

    let new_device = AuthSessionScope {
        device_id: 12,
        auth_session_id: Uuid::now_v7(),
        ..identity.clone()
    };
    assert_eq!(
        begin_envelope_sync(&mut conn, &new_device).unwrap(),
        InitialSyncPositions {
            pts: high + 33,
            seq: high + 28,
            acked_qts: 0,
            established_baseline: true,
        },
    );
    let new_user = AuthSessionScope {
        user_id: 21,
        auth_session_id: Uuid::now_v7(),
        ..identity.clone()
    };
    assert_eq!(
        begin_envelope_sync(&mut conn, &new_user).unwrap(),
        InitialSyncPositions {
            pts: 0,
            seq: 0,
            acked_qts: 0,
            established_baseline: true,
        },
    );
    let wrong_tenant = AuthSessionScope {
        tenant_id: foreign,
        ..identity
    };
    assert!(matches!(
        begin_envelope_sync(&mut conn, &wrong_tenant),
        Err(RepositoryError::Validation(_))
    ));
}

/// Dispatches getState through the authenticated wire2 registry with and without v2 negotiation.
#[tokio::test]
async fn negotiated_get_state_reads_postgres_positions_and_records_the_baseline() {
    use im_protocol::protocol::{
        api_response, updates_state, ApiMethodId, ApiRequest, MessagesAckInboxRequest,
        MessagesAckInboxResponse, MessagesGetInboxRequest, MessagesGetInboxResponse,
        UpdatesGetStateResponse,
    };
    use mp_server::messaging::{
        gateway::{
            audit::GatewayAuditLogger,
            method_registry::MethodRegistry,
            rate_limiter::{RateLimitConfig, RateLimiter},
        },
        messages_stub_handlers::register_messages_with_envelope_inbox,
        update_state::UpdateStateManager,
        updates_handlers::UpdatesGetStateHandler,
    };
    use mp_server::updates::{config::UpdatesConfig, manager::UpdatesManager};
    use prost::Message;

    let client_key = [0x52; 32];
    let device_id = im_protocol::wire2::device_id_for_static_key(
        &im_protocol::wire2::keys::x25519_public(&client_key),
    );
    let (url, tenant, _) = first_sync_fixture("envelope_get_state_rpc", device_id);
    let pool = envelope_test_pool(&url);
    let manager = Arc::new(UpdatesManager::with_config(
        Arc::new(UpdateStateManager::new()),
        UpdatesConfig::default(),
    ));
    let mut server = envelope_test_server();
    server.rpc_server_mut().register_handler(Box::new(
        UpdatesGetStateHandler::new(Arc::clone(&manager)).with_envelope_pool(pool.clone()),
    ));
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    register_messages_with_envelope_inbox(&mut registry, pool.clone());
    let inbox_method = ApiMethodId::ApiMessagesGetInbox as i32;
    let meta = registry.get_meta(inbox_method).unwrap();
    assert!(meta.requires_auth);
    assert!(!meta.mutating);
    let ack_method = ApiMethodId::ApiMessagesAckInbox as i32;
    let ack_meta = registry.get_meta(ack_method).unwrap();
    assert!(ack_meta.requires_auth);
    assert!(ack_meta.mutating);
    for handler in registry.take_handlers() {
        if [inbox_method, ack_method].contains(&handler.method_id()) {
            server.rpc_server_mut().register_handler(handler);
        }
    }
    let request = ApiRequest {
        request_id: 1,
        method_id: ApiMethodId::ApiUpdatesGetstate as i32,
        app_id: 7,
        ..Default::default()
    };
    let high = 1_i64 << 32;
    let inbox = ApiRequest {
        request_id: 2,
        method_id: inbox_method,
        params: MessagesGetInboxRequest {
            after_qts: high + 17,
            limit: 1,
        }
        .encode_to_vec(),
        ..request.clone()
    };
    let ack = ApiRequest {
        request_id: 4,
        method_id: ack_method,
        params: MessagesAckInboxRequest { max_qts: high + 18 }.encode_to_vec(),
        ..request.clone()
    };

    for (connection_id, protocol_session_id, v2) in
        [("envelope-legacy", 20, false), ("envelope-v2", 21, true)]
    {
        let scope = AuthSessionScope {
            tenant_id: tenant,
            app_id: 7,
            user_id: 10,
            device_id,
            protocol_session_id,
            auth_session_id: Uuid::now_v7(),
        };
        bind_envelope_test_connection(&server, &scope, connection_id, client_key, v2).await;
        let prior = server
            .dispatch_connection_request(
                connection_id,
                device_id,
                protocol_session_id,
                inbox.clone(),
            )
            .await;
        let Some(api_response::Result::Error(error)) = prior.result else {
            panic!("inbox page returned before the connection synchronized");
        };
        assert_eq!(error.code, if v2 { 428 } else { 501 });
        let response = server
            .dispatch_connection_request(
                connection_id,
                device_id,
                protocol_session_id,
                request.clone(),
            )
            .await;
        assert!(response.success, "{response:?}");
        if v2 {
            let connection = server
                .online_registry()
                .get_connection_context(connection_id)
                .unwrap();
            assert!(connection.record_enqueued_inbox_response(&request, &response));
            let premature = server
                .dispatch_connection_request(
                    connection_id,
                    device_id,
                    protocol_session_id,
                    ack.clone(),
                )
                .await;
            let Some(api_response::Result::Error(error)) = premature.result else {
                panic!("inbox confirmed an undelivered position");
            };
            assert_eq!(error.code, 400);
            assert!(error.message.ends_with("QTS_ACK_BEYOND_DELIVERED"));
            let page = server
                .dispatch_connection_request(
                    connection_id,
                    device_id,
                    protocol_session_id,
                    inbox.clone(),
                )
                .await;
            assert!(page.success, "{page:?}");
            assert!(connection.record_enqueued_inbox_response(&inbox, &page));
            let Some(api_response::Result::Data(bytes)) = page.result else {
                panic!("missing inbox data");
            };
            let page = MessagesGetInboxResponse::decode(bytes.as_slice()).unwrap();
            assert_eq!(
                (page.covered_qts, page.head_qts, page.has_more),
                (high + 18, high + 24, true)
            );
            assert_eq!(page.entries.len(), 1);
            assert_eq!(page.entries[0].qts, high + 18);
            assert_eq!(connection.delivered_inbox_qts(), Some(high + 18));

            let ahead = server
                .dispatch_connection_request(
                    connection_id,
                    device_id,
                    protocol_session_id,
                    ApiRequest {
                        request_id: 3,
                        params: MessagesGetInboxRequest {
                            after_qts: high + 25,
                            limit: 1,
                        }
                        .encode_to_vec(),
                        ..inbox.clone()
                    },
                )
                .await;
            let Some(api_response::Result::Error(error)) = ahead.result else {
                panic!("inbox accepted a position beyond the head");
            };
            assert_eq!(error.code, 400);
            assert!(error.message.ends_with("SYNC_POSITION_AHEAD"));
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&error.details).ok(),
                Some(serde_json::json!({
                    "queue": "qts",
                    "client": (high + 25).to_string(),
                    "server": (high + 24).to_string(),
                }))
            );
            assert_eq!(connection.delivered_inbox_qts(), Some(high + 18));

            for (request_id, expected) in [(5, 1), (6, 0)] {
                let confirmation = server
                    .dispatch_connection_request(
                        connection_id,
                        device_id,
                        protocol_session_id,
                        ApiRequest {
                            request_id,
                            ..ack.clone()
                        },
                    )
                    .await;
                let Some(api_response::Result::Data(bytes)) = confirmation.result else {
                    panic!("missing inbox confirmation data");
                };
                let acked = MessagesAckInboxResponse::decode(bytes.as_slice()).unwrap();
                assert_eq!(acked.acked, expected);
            }
            let remaining = mp_server::repository::diesel_impl::envelope_inbox::read_device_inbox(
                &mut pool.get().unwrap(),
                &scope,
                high + 17,
                0,
            )
            .unwrap();
            assert_eq!(remaining.entries.len(), 1);
            assert_eq!(remaining.entries[0].qts, high + 20);
        }
        let Some(api_response::Result::Data(bytes)) = response.result else {
            panic!("missing getState data");
        };
        let state = UpdatesGetStateResponse::decode(bytes.as_slice()).unwrap();
        let Some(updates_state::Kind::UpdatesState(legacy)) = state.result.unwrap().kind else {
            panic!("missing legacy getState result");
        };
        assert_eq!(
            has_sync_baseline(&mut pool.get().unwrap(), &scope).unwrap(),
            v2
        );
        assert_eq!(legacy.has_im_state, v2);
        if v2 {
            let positions = state.sync_state.expect("negotiated v2 sync state");
            assert_eq!(
                (positions.pts, positions.seq, positions.qts),
                (high + 33, high + 28, high + 17)
            );
        } else {
            assert!(state.sync_state.is_none());
        }
    }

    server
        .rpc_server_mut()
        .register_handler(Box::new(UpdatesGetStateHandler::new(manager)));
    let unavailable = server
        .dispatch_connection_request(
            "envelope-v2",
            device_id,
            21,
            ApiRequest {
                request_id: 2,
                ..request
            },
        )
        .await;
    assert!(!unavailable.success);
    let Some(api_response::Result::Error(error)) = unavailable.result else {
        panic!("missing getState storage error");
    };
    assert_eq!(error.code, 503);
    assert!(error.message.ends_with("IM_ENVELOPE_SYNC_UNAVAILABLE"));
}

/// Exercises full-width v2 differences through the authenticated RPC dispatcher.
#[tokio::test]
async fn negotiated_difference_serves_pages_and_recovery_without_changing_legacy() {
    use im_protocol::protocol::{
        api_response, updates_difference::Kind, updates_state, ApiMethodId, ApiRequest, UkMessage,
        UpdateDeleteMessagesCtor, UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse,
    };
    use mp_server::messaging::{
        update_state::UpdateStateManager, updates_handlers::UpdatesGetDifferenceHandler,
    };
    use mp_server::updates::manager::UpdatesManager;

    let client_key = [0x53; 32];
    let device_id = im_protocol::wire2::device_id_for_static_key(
        &im_protocol::wire2::keys::x25519_public(&client_key),
    );
    let (url, tenant_id, _) = first_sync_fixture("envelope_difference_rpc", device_id);
    let mut conn = PgConnection::establish(&url).unwrap();
    let high = 1_i64 << 32;
    let partition = UpdatePartitionKey::User {
        app_id: 7,
        user_id: 10,
    }
    .to_db_key();
    let legacy_message = UkMessage::default();
    let new_message = UkUpdate {
        kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
            message: Some(legacy_message.clone()),
            pts_count: 1,
            ..Default::default()
        })),
    };
    let deletion = UkUpdate {
        kind: Some(uk_update::Kind::UpdateDeleteMessages(
            UpdateDeleteMessagesCtor {
                messages: vec![11],
                pts_count: 1,
                ..Default::default()
            },
        )),
    };
    let new_message_hex = hex::encode(new_message.encode_to_vec());
    let deletion_hex = hex::encode(deletion.encode_to_vec());
    conn.batch_execute(&format!(
        "INSERT INTO ab_im.pts_messages
            (partition_key, tenant_id, app_id, user_id, pts, pts_count, message_data, created_at)
         VALUES ('{partition}', '{tenant_id}', 7, 10, {high} + 32, 1, decode('{new_message_hex}', 'hex'), 1),
                ('{partition}', '{tenant_id}', 7, 10, {high} + 33, 1, decode('{deletion_hex}', 'hex'), 1);
         INSERT INTO ab_im.im_state_entries (tenant_id, app_id, user_id, entity_key, seq, removed, rev)
         VALUES ('{tenant_id}', 7, 10, 'dialog:1', {high} + 27, false, 1),
                ('{tenant_id}', 7, 10, 'dialog:2', {high} + 28, true, 2);"
    )).unwrap();
    let scope = AuthSessionScope {
        tenant_id,
        app_id: 7,
        user_id: 10,
        device_id,
        protocol_session_id: 21,
        auth_session_id: Uuid::now_v7(),
    };
    let mut server = envelope_test_server();
    let manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    server.rpc_server_mut().register_handler(Box::new(
        UpdatesGetDifferenceHandler::new(manager).with_envelope_pool(envelope_test_pool(&url)),
    ));
    let connection = "difference-v2";
    bind_envelope_test_connection(&server, &scope, connection, client_key, true).await;
    let old_scope = AuthSessionScope {
        protocol_session_id: 22,
        ..scope.clone()
    };
    let old_connection = "difference-legacy";
    bind_envelope_test_connection(&server, &old_scope, old_connection, client_key, false).await;

    let initial = SyncState {
        pts: high + 31,
        seq: high + 26,
        qts: high + 17,
        date: 1,
    };
    let request = |state: Option<SyncState>| ApiRequest {
        request_id: 1,
        app_id: 7,
        method_id: ApiMethodId::ApiUpdatesGetdifference as i32,
        params: UpdatesGetDifferenceRequest {
            from_state: state,
            pts_limit: Some(1),
            seq_limit: Some(1),
            qts_limit: Some(1),
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let dispatch =
        |state| server.dispatch_connection_request(connection, device_id, 21, request(state));
    let decode = |response: im_protocol::protocol::ApiResponse| {
        let Some(api_response::Result::Data(data)) = response.result else {
            panic!("expected difference response, got {response:?}");
        };
        UpdatesGetDifferenceResponse::decode(data.as_slice()).unwrap()
    };
    let error = |response: im_protocol::protocol::ApiResponse, status, reason: &str| {
        let Some(api_response::Result::Error(error)) = response.result else {
            panic!("expected {reason}, got {response:?}");
        };
        assert_eq!(error.code, status, "{error:?}");
        assert!(error.message.ends_with(reason), "{error:?}");
        error
    };
    error(
        dispatch(Some(initial.clone())).await,
        428,
        "SYNC_BASELINE_REQUIRED",
    );
    assert!(
        begin_envelope_sync(&mut conn, &scope)
            .unwrap()
            .established_baseline
    );

    let legacy = server
        .dispatch_connection_request(old_connection, device_id, 22, request(None))
        .await;
    assert!(decode(legacy).sync_state.is_none());
    let unnegotiated = server
        .dispatch_connection_request(
            old_connection,
            device_id,
            22,
            request(Some(initial.clone())),
        )
        .await;
    error(
        unnegotiated,
        501,
        "IM_ENVELOPE_DIFFERENCE_V2_NOT_IMPLEMENTED",
    );

    let first_request = request(Some(initial.clone()));
    let first_response = server
        .dispatch_connection_request(connection, device_id, 21, first_request.clone())
        .await;
    let transport = server
        .online_registry()
        .get_connection_context(connection)
        .unwrap();
    let old_transport = server
        .online_registry()
        .get_connection_context(old_connection)
        .unwrap();
    assert_eq!(transport.delivered_inbox_qts(), None);
    assert!(transport.record_enqueued_inbox_response(&first_request, &first_response));
    assert_eq!(transport.delivered_inbox_qts(), Some(high + 18));
    assert_eq!(old_transport.delivered_inbox_qts(), None);
    let first = decode(first_response);
    let first_state = first.sync_state.unwrap();
    assert_eq!(
        (first_state.pts, first_state.seq, first_state.qts),
        (high + 32, high + 27, high + 18)
    );
    assert!(first_state.date > initial.date);
    let Some(Kind::UpdatesDifferenceSlice(page)) = first.result.unwrap().kind else {
        panic!("expected first slice");
    };
    assert_eq!(page.new_messages, [legacy_message]);
    assert!(page.other_updates.is_empty());
    assert_eq!(page.state_entries[0].seq, high + 27);
    assert_eq!(page.qts_entries[0].qts, high + 18);
    assert!(matches!(page.intermediate_state.unwrap().kind,
        Some(updates_state::Kind::UpdatesState(state)) if state.has_im_state));

    let second = decode(dispatch(Some(first_state)).await);
    let final_state = second.sync_state.unwrap();
    assert_eq!(
        (final_state.pts, final_state.seq, final_state.qts),
        (high + 33, high + 28, high + 24)
    );
    let Some(Kind::UpdatesDifference(page)) = second.result.unwrap().kind else {
        panic!("expected final page");
    };
    assert_eq!(page.other_updates, [deletion]);
    assert!(page.new_messages.is_empty());
    assert!(page.state_entries[0].removed);
    assert_eq!(page.qts_entries[0].qts, high + 20);
    assert!(matches!(page.state.unwrap().kind,
        Some(updates_state::Kind::UpdatesState(state)) if state.has_im_state));

    let empty = decode(dispatch(Some(final_state.clone())).await);
    assert!(matches!(
        empty.result.unwrap().kind,
        Some(Kind::UpdatesDifferenceEmpty(_))
    ));
    let qts_only = decode(
        dispatch(Some(SyncState {
            qts: high + 20,
            ..final_state.clone()
        }))
        .await,
    );
    assert_eq!(qts_only.sync_state.unwrap().qts, high + 24);
    assert!(
        matches!(qts_only.result.unwrap().kind, Some(Kind::UpdatesDifference(page)) if page.qts_entries.is_empty())
    );

    let ahead = error(
        dispatch(Some(SyncState {
            pts: high + 34,
            qts: high + 25,
            ..final_state.clone()
        }))
        .await,
        400,
        "SYNC_POSITION_AHEAD",
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&ahead.details).unwrap(),
        serde_json::json!({
            "queue": "pts", "client": (high + 34).to_string(), "server": (high + 33).to_string(),
        })
    );
    error(
        dispatch(Some(SyncState {
            date: -1,
            ..final_state
        }))
        .await,
        400,
        "PERSISTENT_TIMESTAMP_INVALID",
    );

    conn.batch_execute(&format!(
        "UPDATE ab_im.im_state_counters SET seq_floor = {high} + 27
         WHERE tenant_id = '{tenant_id}' AND app_id = 7 AND user_id = 10;"
    ))
    .unwrap();
    let expired = decode(dispatch(Some(initial.clone())).await);
    let recovery = expired.sync_state.unwrap();
    assert_eq!(
        (recovery.pts, recovery.seq, recovery.qts),
        (high + 33, high + 28, high + 17)
    );
    assert!(
        matches!(expired.result.unwrap().kind, Some(Kind::UpdatesDifferenceTooLong(page))
        if page.seq_too_long && !page.pts_too_long && page.state == Some(recovery))
    );
    let expired = decode(
        dispatch(Some(SyncState {
            pts: high + 29,
            seq: high + 27,
            ..initial
        }))
        .await,
    );
    assert!(
        matches!(expired.result.unwrap().kind, Some(Kind::UpdatesDifferenceTooLong(page))
        if page.pts_too_long && !page.seq_too_long)
    );
}

/// Holds a real database read open while dispatching requests from two authenticated links.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v2_difference_rejects_overlaps_only_on_the_same_connection() {
    use std::time::Duration;

    use im_protocol::protocol::{
        api_response, ApiMethodId, ApiRequest, UpdatesGetDifferenceRequest,
    };
    use mp_server::messaging::{
        update_state::UpdateStateManager, updates_handlers::UpdatesGetDifferenceHandler,
    };
    use mp_server::updates::manager::UpdatesManager;

    let client_key = [0x54; 32];
    let device_id = im_protocol::wire2::device_id_for_static_key(
        &im_protocol::wire2::keys::x25519_public(&client_key),
    );
    let (url, tenant_id, _) = first_sync_fixture("envelope_difference_overlap", device_id);
    let mut conn = PgConnection::establish(&url).unwrap();
    let mut monitor = PgConnection::establish(&url).unwrap();
    let scope = AuthSessionScope {
        tenant_id,
        app_id: 7,
        user_id: 10,
        device_id,
        protocol_session_id: 31,
        auth_session_id: Uuid::now_v7(),
    };
    let sibling = AuthSessionScope {
        protocol_session_id: 32,
        ..scope.clone()
    };
    assert!(
        begin_envelope_sync(&mut conn, &scope)
            .unwrap()
            .established_baseline
    );
    let mut server = envelope_test_server();
    let manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    server.rpc_server_mut().register_handler(Box::new(
        UpdatesGetDifferenceHandler::new(manager).with_envelope_pool(envelope_test_pool(&url)),
    ));
    let connection = "difference-overlap";
    let sibling_connection = "difference-overlap-sibling";
    bind_envelope_test_connection(&server, &scope, connection, client_key, true).await;
    bind_envelope_test_connection(&server, &sibling, sibling_connection, client_key, true).await;
    let server = Arc::new(server);
    let high = 1_i64 << 32;
    let cursor = SyncState {
        pts: high + 33,
        seq: high + 28,
        qts: high + 24,
        date: 1,
    };
    let request = |id, params: UpdatesGetDifferenceRequest| ApiRequest {
        request_id: id,
        app_id: 7,
        method_id: ApiMethodId::ApiUpdatesGetdifference as i32,
        params: params.encode_to_vec(),
        ..Default::default()
    };
    let valid = UpdatesGetDifferenceRequest {
        from_state: Some(cursor),
        ..Default::default()
    };
    let dispatch = |connection, session, request| {
        let server = Arc::clone(&server);
        tokio::spawn(async move {
            server
                .dispatch_connection_request(connection, device_id, session, request)
                .await
        })
    };
    conn.batch_execute("BEGIN; LOCK TABLE ab_im.im_sync_sessions IN ACCESS EXCLUSIVE MODE")
        .unwrap();
    let first = dispatch(connection, 31, request(1, valid.clone()));
    assert!(
        wait_for_envelope_readers(&mut monitor, "ab_im.im_sync_sessions", 1).await,
        "first difference must be waiting in PostgreSQL"
    );
    let direct_server = Arc::clone(&server);
    let overlap_request = request(2, valid.clone());
    let mut overlap = tokio::spawn(async move {
        direct_server
            .dispatch_api_request(overlap_request, device_id, 31, connection.to_owned())
            .await
            .unwrap()
    });
    let early_overlap = tokio::time::timeout(Duration::from_secs(1), &mut overlap).await;
    let Some(conflict) = early_overlap.ok().map(Result::unwrap) else {
        conn.batch_execute("ROLLBACK").unwrap();
        assert!(first.await.unwrap().success);
        let completed = overlap.await.unwrap();
        panic!("same-link difference waited for storage instead of returning 409: {completed:?}");
    };
    assert!(
        matches!(conflict.result, Some(api_response::Result::Error(error))
        if error.code == 409 && error.message.ends_with("SYNC_DIFFERENCE_IN_PROGRESS"))
    );

    for (id, params, reason) in [
        (
            3,
            UpdatesGetDifferenceRequest {
                seq_limit: Some(-1),
                ..valid.clone()
            },
            "LIMIT_INVALID",
        ),
        (
            4,
            UpdatesGetDifferenceRequest {
                from_state: Some(SyncState {
                    date: -1,
                    ..valid.from_state.clone().unwrap()
                }),
                ..valid.clone()
            },
            "PERSISTENT_TIMESTAMP_INVALID",
        ),
    ] {
        let invalid = dispatch(connection, 31, request(id, params)).await.unwrap();
        assert!(
            matches!(invalid.result, Some(api_response::Result::Error(error))
            if error.code == 400 && error.message.ends_with(reason))
        );
    }
    let other = dispatch(sibling_connection, 32, request(5, valid.clone()));
    assert!(
        wait_for_envelope_readers(&mut monitor, "ab_im.im_sync_sessions", 2).await,
        "sibling must enter storage independently"
    );
    conn.batch_execute("ROLLBACK").unwrap();
    let first = first.await.unwrap();
    let other = other.await.unwrap();
    assert!(first.success && other.success, "{first:?} {other:?}");
    assert!(
        dispatch(connection, 31, request(6, valid))
            .await
            .unwrap()
            .success
    );
}

/// Observes blocked synchronization reads without taking a relation lock on the fixture.
async fn wait_for_envelope_readers(conn: &mut PgConnection, relation: &str, expected: i64) -> bool {
    use std::time::Duration;

    use diesel::{
        sql_types::{BigInt, Text},
        QueryableByName, RunQueryDsl,
    };

    #[derive(QueryableByName)]
    struct PendingReads {
        #[diesel(sql_type = BigInt)]
        total: i64,
    }

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let waits = diesel::sql_query(
                "SELECT count(*) AS total FROM pg_locks
                 WHERE database = (SELECT oid FROM pg_database WHERE datname = current_database())
                   AND relation = to_regclass($1)
                   AND mode = 'AccessShareLock' AND NOT granted",
            )
            .bind::<Text, _>(relation)
            .get_result::<PendingReads>(conn)
            .unwrap();
            if waits.total == expected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .is_ok()
}

/// Refreshes only the successful request's authorization without changing its original baseline.
#[tokio::test]
async fn v2_sync_refreshes_only_the_active_authorization_once_per_hour() {
    use chrono::{DateTime, TimeDelta, Utc};
    use diesel::sql_types::{Bool, Nullable, Timestamptz, Uuid as SqlUuid};
    use diesel::{QueryableByName, RunQueryDsl};
    use im_protocol::protocol::{
        api_response, ApiMethodId, ApiRequest, UpdatesGetDifferenceRequest,
    };
    use mp_server::messaging::{
        update_state::UpdateStateManager,
        updates_handlers::{UpdatesGetDifferenceHandler, UpdatesGetStateHandler},
    };
    use mp_server::updates::manager::UpdatesManager;

    #[derive(Debug, PartialEq, QueryableByName)]
    struct SyncTimes {
        #[diesel(sql_type = Timestamptz)]
        created_at: DateTime<Utc>,
        #[diesel(sql_type = Nullable<Timestamptz>)]
        first_state_at: Option<DateTime<Utc>>,
        #[diesel(sql_type = Timestamptz)]
        last_seen_at: DateTime<Utc>,
    }

    let client_key = [0x55; 32];
    let device_id = im_protocol::wire2::device_id_for_static_key(
        &im_protocol::wire2::keys::x25519_public(&client_key),
    );
    let (url, tenant_id, _) = first_sync_fixture("envelope_sync_activity", device_id);
    let mut conn = PgConnection::establish(&url).unwrap();
    let scopes = [41, 42, 43].map(|protocol_session_id| AuthSessionScope {
        tenant_id,
        app_id: 7,
        user_id: 10,
        device_id,
        protocol_session_id,
        auth_session_id: Uuid::now_v7(),
    });
    let pool = envelope_test_pool(&url);
    let mut server = envelope_test_server();
    let manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    server.rpc_server_mut().register_handler(Box::new(
        UpdatesGetStateHandler::new(manager.clone()).with_envelope_pool(pool.clone()),
    ));
    server.rpc_server_mut().register_handler(Box::new(
        UpdatesGetDifferenceHandler::new(manager).with_envelope_pool(pool),
    ));
    let connections = ["activity-state", "activity-difference", "activity-pending"];
    for (scope, connection) in scopes.iter().zip(connections) {
        diesel::sql_query(format!(
            "INSERT INTO ab_im.im_sync_sessions
                (tenant_id, app_id, user_id, device_id, auth_session_id, created_at, first_state_at, last_seen_at)
             VALUES ('{tenant_id}', 7, 10, {device_id}, $1, now() - interval '4 hours',
                     CASE WHEN $2 THEN now() - interval '3 hours' ELSE NULL END,
                     now() - interval '2 hours')",
        ))
        .bind::<SqlUuid, _>(scope.auth_session_id)
        .bind::<Bool, _>(scope.protocol_session_id != 43)
        .execute(&mut conn).unwrap();
        bind_envelope_test_connection(&server, scope, connection, client_key, true).await;
        // These links are already classified, so the test measures sync-triggered activity.
        server
            .online_registry()
            .mark_connection_role(connection, im_protocol::server::ConnectionRole::Normal)
            .unwrap();
    }
    let read_times = |conn: &mut PgConnection, auth_session_id| {
        diesel::sql_query(
            "SELECT created_at, first_state_at, last_seen_at
            FROM ab_im.im_sync_sessions WHERE auth_session_id = $1",
        )
        .bind::<SqlUuid, _>(auth_session_id)
        .get_result::<SyncTimes>(conn)
        .unwrap()
    };
    let original = scopes
        .each_ref()
        .map(|scope| read_times(&mut conn, scope.auth_session_id));
    let high = 1_i64 << 32;
    let get_state = ApiRequest {
        request_id: 1,
        app_id: 7,
        method_id: ApiMethodId::ApiUpdatesGetstate as i32,
        ..Default::default()
    };
    let difference = |qts| ApiRequest {
        request_id: 2,
        app_id: 7,
        method_id: ApiMethodId::ApiUpdatesGetdifference as i32,
        params: UpdatesGetDifferenceRequest {
            from_state: Some(SyncState {
                pts: high + 33,
                seq: high + 28,
                qts,
                date: 1,
            }),
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let dispatch = |index: usize, request| {
        server.dispatch_connection_request(
            connections[index],
            device_id,
            scopes[index].protocol_session_id,
            request,
        )
    };
    for (index, qts, status) in [(1, high + 25, 400), (2, high + 24, 428)] {
        let response = dispatch(index, difference(qts)).await;
        assert!(
            matches!(response.result, Some(api_response::Result::Error(error)) if error.code == status)
        );
        assert_eq!(
            read_times(&mut conn, scopes[index].auth_session_id),
            original[index]
        );
    }
    for (index, request) in [(0, get_state), (1, difference(high + 24))] {
        let auth_session_id = scopes[index].auth_session_id;
        assert_eq!(read_times(&mut conn, auth_session_id), original[index]);
        let response = dispatch(index, request.clone()).await;
        assert!(response.success, "{response:?}");
        let refreshed = read_times(&mut conn, auth_session_id);
        assert!(
            refreshed.last_seen_at - original[index].last_seen_at >= TimeDelta::hours(1),
            "successful sync must refresh the old authorization: {refreshed:?}"
        );
        assert_eq!(refreshed.created_at, original[index].created_at);
        assert_eq!(refreshed.first_state_at, original[index].first_state_at);
        assert!(dispatch(index, request).await.success);
        assert_eq!(read_times(&mut conn, auth_session_id), refreshed);
    }
    assert_eq!(
        read_times(&mut conn, scopes[2].auth_session_id),
        original[2]
    );
}

/// Proves that posts made during synchronization are either pushed or included in a fresh snapshot.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v2_push_gate_opens_after_baseline_check_and_before_the_cursor_snapshot() {
    use im_protocol::protocol::{
        api_response, uk_updates, ApiMethodId, ApiRequest, UkUpdates, UpdatesGetDifferenceRequest,
        UpdatesGetDifferenceResponse, UpdatesTooLongCtor,
    };
    use im_protocol::server::ConnectionRole;
    use mp_server::messaging::{
        update_state::UpdateStateManager,
        updates_handlers::{UpdatesGetDifferenceHandler, UpdatesGetStateHandler},
    };
    use mp_server::updates::manager::UpdatesManager;

    let client_key = [0x56; 32];
    let device_id = im_protocol::wire2::device_id_for_static_key(
        &im_protocol::wire2::keys::x25519_public(&client_key),
    );
    let (url, tenant_id, _) = first_sync_fixture("envelope_push_gate", device_id);
    let mut heads = PgConnection::establish(&url).unwrap();
    let mut baseline = PgConnection::establish(&url).unwrap();
    let mut monitor = PgConnection::establish(&url).unwrap();
    let scope = AuthSessionScope {
        tenant_id,
        app_id: 7,
        user_id: 10,
        device_id,
        protocol_session_id: 51,
        auth_session_id: Uuid::now_v7(),
    };
    let resumed = AuthSessionScope {
        protocol_session_id: 52,
        ..scope.clone()
    };
    let new_login = AuthSessionScope {
        protocol_session_id: 53,
        auth_session_id: Uuid::now_v7(),
        ..scope.clone()
    };
    let legacy = AuthSessionScope {
        protocol_session_id: 54,
        ..scope.clone()
    };
    let pool = envelope_test_pool(&url);
    let manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    let mut server = envelope_test_server();
    server.rpc_server_mut().register_handler(Box::new(
        UpdatesGetStateHandler::new(manager.clone()).with_envelope_pool(pool.clone()),
    ));
    server.rpc_server_mut().register_handler(Box::new(
        UpdatesGetDifferenceHandler::new(manager).with_envelope_pool(pool),
    ));
    let initial_id = "gate-initial";
    let resumed_id = "gate-resume";
    let pending_id = "gate-new-login";
    let legacy_id = "gate-legacy";
    let mut sinks = Vec::new();
    for (scope, connection, v2) in [
        (&scope, initial_id, true),
        (&resumed, resumed_id, true),
        (&new_login, pending_id, true),
        (&legacy, legacy_id, false),
    ] {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        bind_envelope_test_transport(
            &server,
            scope,
            GetStateTestConnection(connection, Some(tx)),
            client_key,
            v2,
        )
        .await;
        server
            .online_registry()
            .mark_connection_role(connection, ConnectionRole::Normal)
            .unwrap();
        sinks.push(rx);
    }
    let [mut initial_frames, mut resumed_frames, mut pending_frames, mut legacy_frames] =
        sinks.try_into().unwrap();
    let server = Arc::new(server);
    let update = UkUpdates {
        kind: Some(uk_updates::Kind::UpdatesTooLong(UpdatesTooLongCtor {})),
    };
    let push = |connection| server.send_update_to_connection(10, connection, update.clone());
    assert!(
        push(initial_id).await.is_err(),
        "authenticated normal v2 link accepted push before sync"
    );
    assert!(push(legacy_id).await.is_ok());
    assert!(legacy_frames.try_recv().is_ok());
    assert_eq!(
        server
            .broadcast_update_to_user_for_app(10, 7, update.clone())
            .await
            .unwrap(),
        1
    );
    assert!(legacy_frames.try_recv().is_ok());
    server
        .send_update_to_device(10, device_id, update.clone())
        .await
        .unwrap();
    assert!(legacy_frames.try_recv().is_ok());
    assert!(
        initial_frames.try_recv().is_err()
            && resumed_frames.try_recv().is_err()
            && pending_frames.try_recv().is_err()
    );

    let high = 1_i64 << 32;
    let difference = ApiRequest {
        request_id: 2,
        app_id: 7,
        method_id: ApiMethodId::ApiUpdatesGetdifference as i32,
        params: UpdatesGetDifferenceRequest {
            from_state: Some(SyncState {
                pts: high + 33,
                seq: high + 28,
                qts: high + 24,
                date: 1,
            }),
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let denied = server
        .dispatch_connection_request(pending_id, device_id, 53, difference.clone())
        .await;
    assert!(matches!(denied.result, Some(api_response::Result::Error(error)) if error.code == 428));
    assert!(push(pending_id).await.is_err());

    let dispatch = |connection, session, request| {
        let server = Arc::clone(&server);
        tokio::spawn(async move {
            server
                .dispatch_connection_request(connection, device_id, session, request)
                .await
        })
    };
    let lock_heads = "BEGIN; LOCK TABLE ab_im.im_state_counters IN ACCESS EXCLUSIVE MODE";
    heads.batch_execute(lock_heads).unwrap();
    let first = dispatch(
        initial_id,
        51,
        ApiRequest {
            request_id: 1,
            app_id: 7,
            method_id: ApiMethodId::ApiUpdatesGetstate as i32,
            ..Default::default()
        },
    );
    assert!(wait_for_envelope_readers(&mut monitor, "ab_im.im_state_counters", 1).await);
    assert!(
        push(initial_id).await.is_ok(),
        "getState had not opened the push gate before storage"
    );
    assert!(initial_frames.try_recv().is_ok());
    assert!(
        push(resumed_id).await.is_err(),
        "another link inherited its sibling's open gate"
    );
    heads.batch_execute("ROLLBACK").unwrap();
    assert!(first.await.unwrap().success);

    baseline
        .batch_execute("BEGIN; LOCK TABLE ab_im.im_sync_sessions IN ACCESS EXCLUSIVE MODE")
        .unwrap();
    heads.batch_execute(lock_heads).unwrap();
    let continuation = dispatch(resumed_id, 52, difference);
    assert!(wait_for_envelope_readers(&mut monitor, "ab_im.im_sync_sessions", 1).await);
    assert!(
        push(resumed_id).await.is_err(),
        "getDifference opened before verifying the login's baseline"
    );
    baseline.batch_execute(&format!(
        "UPDATE ab_im.im_device_qts SET last_qts = {high} + 25
         WHERE tenant_id = '{tenant_id}' AND app_id = 7 AND user_id = 10 AND device_id = {device_id};
         INSERT INTO ab_im.im_qts_entries (tenant_id, app_id, user_id, device_id, qts, kind, gap, date_ms, expires_at)
         VALUES ('{tenant_id}', 7, 10, {device_id}, {high} + 25, 3, decode('0801', 'hex'), 103, now() + interval '1 day');
         COMMIT;"
    )).unwrap();
    assert!(wait_for_envelope_readers(&mut monitor, "ab_im.im_state_counters", 1).await);
    assert!(
        push(resumed_id).await.is_ok(),
        "getDifference had not opened the gate before capturing heads"
    );
    assert!(resumed_frames.try_recv().is_ok());
    assert!(push(pending_id).await.is_err());
    heads.batch_execute("ROLLBACK").unwrap();
    let response = continuation.await.unwrap();
    let Some(api_response::Result::Data(bytes)) = response.result else {
        panic!("difference failed: {response:?}");
    };
    let state = UpdatesGetDifferenceResponse::decode(bytes.as_slice())
        .unwrap()
        .sync_state
        .unwrap();
    assert_eq!(
        state.qts,
        high + 25,
        "update committed before opening was lost from the snapshot"
    );
}

/// Proves that first-sync state and DeviceReady share a transaction and recover after a queue failure.
#[tokio::test]
async fn v2_get_state_enqueues_device_ready_atomically_once_per_login() {
    use diesel::sql_types::{Jsonb, Uuid as SqlUuid};
    use diesel::{QueryableByName, RunQueryDsl};
    use im_protocol::protocol::{api_response, ApiMethodId, ApiRequest, UpdatesGetStateResponse};
    use mp_server::messaging::{
        update_state::UpdateStateManager, updates_handlers::UpdatesGetStateHandler,
    };
    use mp_server::updates::manager::UpdatesManager;
    use serde_json::{json, Value};

    #[derive(QueryableByName)]
    struct DeviceReadyRow {
        #[diesel(sql_type = Jsonb)]
        params: Value,
    }

    let client_key = [0x59; 32];
    let device_id = im_protocol::wire2::device_id_for_static_key(
        &im_protocol::wire2::keys::x25519_public(&client_key),
    );
    let (url, tenant_id, foreign_tenant) = first_sync_fixture("envelope_device_ready", device_id);
    let mut conn = PgConnection::establish(&url).unwrap();
    let pool = envelope_test_pool(&url);
    let [first, sibling, legacy] = [51, 52, 53].map(|protocol_session_id| AuthSessionScope {
        tenant_id,
        app_id: 7,
        user_id: 10,
        device_id,
        protocol_session_id,
        auth_session_id: Uuid::now_v7(),
    });
    let mut server = envelope_test_server();
    let manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    server.rpc_server_mut().register_handler(Box::new(
        UpdatesGetStateHandler::new(manager).with_envelope_pool(pool.clone()),
    ));
    for (scope, connection, v2) in [
        (&first, "ready-first", true),
        (&first, "ready-same-login", true),
        (&sibling, "ready-sibling", true),
        (&legacy, "ready-legacy", false),
    ] {
        bind_envelope_test_connection(&server, scope, connection, client_key, v2).await;
    }
    let request = ApiRequest {
        request_id: 1,
        app_id: 7,
        method_id: ApiMethodId::ApiUpdatesGetstate as i32,
        ..Default::default()
    };
    let dispatch = |id, session_id| {
        server.dispatch_connection_request(id, device_id, session_id, request.clone())
    };
    let jobs = |db: &mut PgConnection, tenant| {
        diesel::sql_query(
            "SELECT params FROM mp_platform.async_job
             WHERE tenant_id = $1 AND kind = 'im.device_ready'
             ORDER BY created_at, id",
        )
        .bind::<SqlUuid, _>(tenant)
        .load::<DeviceReadyRow>(db)
        .unwrap()
    };

    conn.batch_execute(
        "ALTER TABLE mp_platform.async_job ADD CONSTRAINT fixture_reject_ready
         CHECK (kind <> 'im.device_ready') NOT VALID",
    )
    .unwrap();
    let failed_enqueue = dispatch("ready-first", first.protocol_session_id).await;
    let Some(api_response::Result::Data(bytes)) = failed_enqueue.result else {
        panic!("queue failure must still return the synchronization snapshot: {failed_enqueue:?}");
    };
    assert!(UpdatesGetStateResponse::decode(bytes.as_slice())
        .unwrap()
        .sync_state
        .is_some());
    assert!(
        !has_sync_baseline(&mut pool.get().unwrap(), &first).unwrap(),
        "the first-state marker must roll back when its durable job cannot be enqueued"
    );
    assert!(jobs(&mut conn, tenant_id).is_empty());
    conn.batch_execute("ALTER TABLE mp_platform.async_job DROP CONSTRAINT fixture_reject_ready")
        .unwrap();

    let (one, two) = tokio::join!(
        dispatch("ready-first", first.protocol_session_id),
        dispatch("ready-same-login", first.protocol_session_id)
    );
    assert!(one.success && two.success);
    assert!(has_sync_baseline(&mut pool.get().unwrap(), &first).unwrap());
    let after_retry = jobs(&mut conn, tenant_id);
    assert_eq!(after_retry.len(), 1);
    let params = &after_retry[0].params;
    assert_eq!(params["app_id"], json!(first.app_id));
    assert_eq!(params["user_id"], json!(first.user_id));
    assert_eq!(params["device_id"], json!(first.device_id));
    assert_eq!(params["auth_session_id"], json!(first.auth_session_id));
    assert_eq!(
        params["dedup_key"],
        json!(format!(
            "device_ready:7:10:{device_id}:{}",
            first.auth_session_id
        ))
    );
    assert_eq!(params["response_enqueued"], json!(false));
    assert!(params["at_ms"].as_i64().unwrap() > 0);
    assert!(
        dispatch("ready-legacy", legacy.protocol_session_id)
            .await
            .success
    );
    assert_eq!(jobs(&mut conn, tenant_id).len(), 1);
    assert!(
        dispatch("ready-sibling", sibling.protocol_session_id)
            .await
            .success
    );
    let all = jobs(&mut conn, tenant_id);
    assert_eq!(all.len(), 2);
    assert_eq!(
        all[1].params["auth_session_id"],
        json!(sibling.auth_session_id)
    );
    assert!(jobs(&mut conn, foreign_tenant).is_empty());
}

/// Exercises the negotiated send through the gateway registry and the restricted PostgreSQL pool.
#[tokio::test]
async fn should_commit_plain_dm_batch_and_read_it_for_both_participants() {
    use im_protocol::protocol::{
        api_response, message_content, message_envelope, ApiMethodId, ApiRequest, ConversationKind,
        ConversationRef, E2eeSendContext, MessageContent, MessageEnvelope,
        MessagesGetPeerDialogsRequest, MessagesGetPeerDialogsResponse, MessagesSendRequest,
        MessagesSendResponse, SealedPayload, TextContent, UkUpdates, UpdatesCtor,
        UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse,
    };
    use mp_server::messaging::{
        gateway::{rate_limiter::RateLimitConfig, GatewayAuditLogger, MethodRegistry, RateLimiter},
        message_ops_handlers::MessagesGetPeerDialogsHandler,
        messages_stub_handlers::register_messages_with_envelope_runtime,
        update_state::UpdateStateManager,
        updates_handlers::{UpdatesGetDifferenceHandler, UpdatesGetStateHandler},
    };
    use mp_server::repository::{
        DatabaseManager, DevicePushTokenScope, DeviceTokenEndpointKey, DeviceTokenOwnerRelation,
        RegisterDeviceTokenEndpoint,
    };
    use mp_server::services::device_token_envelope::{
        seal_with_key_version, DeviceTokenEnvelopeContext, DeviceTokenEnvelopeKeyError,
        DeviceTokenEnvelopeKeyProvider, DeviceTokenMaterialKind,
    };
    use mp_server::updates::{
        backends::diesel_unified_backend::DieselUpdatesBackend,
        manager::UpdatesManager,
        push::{
            EndpointExternalPushTokenResolver, ExternalPushFailureStore, ExternalPushProvider,
            ExternalPushRetryWorker, ExternalPushRetryWorkerConfig, PushPayload, PushResult,
        },
    };
    use sha2::{Digest, Sha256};
    use std::time::Duration;

    struct FixtureKey;
    impl DeviceTokenEnvelopeKeyProvider for FixtureKey {
        /// Provides an ephemeral fixture key for sealed test endpoints.
        fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
            Ok((1, [43; 32]))
        }

        /// Resolves only the version used by the fixture.
        fn resolve_key(&self, version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
            (version == 1)
                .then_some([43; 32])
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }
    }

    #[derive(Debug)]
    struct FixtureVendor {
        capture: tokio::sync::mpsc::UnboundedSender<(String, PushPayload)>,
        response: PushResult,
    }

    #[async_trait::async_trait]
    impl ExternalPushProvider for FixtureVendor {
        /// Uses the channel registered by the fixture devices.
        fn name(&self) -> &str {
            "fcm"
        }

        /// Captures what would leave the server without calling a vendor.
        async fn send(&self, token: &str, payload: &PushPayload) -> PushResult {
            self.capture.send((token.into(), payload.clone())).unwrap();
            self.response.clone()
        }

        /// Makes the fixture available immediately.
        fn is_available(&self) -> bool {
            true
        }
    }

    let client_key = [0x56; 32];
    let device_id = im_protocol::wire2::device_id_for_static_key(
        &im_protocol::wire2::keys::x25519_public(&client_key),
    );
    let (url, tenant_id, foreign_tenant) = first_sync_fixture("envelope_send_batch", device_id);
    let mut setup = PgConnection::establish(&url).unwrap();
    setup
        .batch_execute(&format!(
            "WITH account AS (
            INSERT INTO mp_auth.mp_user(tenant_id,user_ref,source,host_app_id,host_user_id)
            SELECT tenant_id,'test_v2_send_recipient_' || app_id,'host',ab_app_id,'receiver-' || app_id
            FROM ab_im.tenant_app_id_mappings WHERE tenant_id='{tenant_id}' AND app_id IN (7, 9)
            RETURNING id,tenant_id,host_user_id
         )
         INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id)
         SELECT id,tenant_id,CASE WHEN host_user_id='receiver-7' THEN 20 ELSE 30 END FROM account;"
        ))
        .unwrap();
    let scope = AuthSessionScope {
        tenant_id,
        app_id: 7,
        user_id: 10,
        device_id,
        protocol_session_id: 21,
        auth_session_id: Uuid::now_v7(),
    };
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    let pool = envelope_test_pool(&url);
    let manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    let owner_pool = diesel::r2d2::Pool::builder()
        .max_size(1)
        .build(diesel::r2d2::ConnectionManager::<PgConnection>::new(
            url.clone(),
        ))
        .unwrap();
    let owner_store = DatabaseManager::with_diesel_pool(owner_pool)
        .device_token_endpoint_repository()
        .unwrap();
    for (tenant_id, app_id, user_id, token) in [
        (tenant_id, 7, 10, "sender"),
        (tenant_id, 7, 20, "recipient"),
        (tenant_id, 9, 20, "wrong-host"),
        (foreign_tenant, 8, 20, "wrong-tenant"),
    ] {
        let caller = DeviceTokenOwnerRelation {
            user_id,
            device_id: 801,
        };
        let key = DeviceTokenEndpointKey {
            tenant_id,
            app_id,
            token_type: 2,
            app_sandbox: false,
            token_hash: format!("{:x}", Sha256::digest(token.as_bytes())),
        };
        let sealed = seal_with_key_version(
            &FixtureKey,
            &DeviceTokenEnvelopeContext {
                scope: DevicePushTokenScope {
                    tenant_id,
                    app_id,
                    user_id,
                    device_id: caller.device_id,
                },
                token_type: key.token_type,
                app_sandbox: false,
                token_hash: key.token_hash.clone(),
            },
            DeviceTokenMaterialKind::Token,
            token.as_bytes(),
        )
        .unwrap();
        owner_store
            .register(RegisterDeviceTokenEndpoint {
                key,
                encrypted_token: sealed.envelope,
                token_key_version: sealed.key_version,
                encrypted_secret: None,
                secret_key_version: None,
                no_muted: false,
                caller,
                owner_snapshot: [caller].into(),
                expected_version: None,
            })
            .await
            .unwrap();
    }
    let runtime_db = DatabaseManager::with_diesel_pool(pool.clone());
    let tokens = Arc::new(EndpointExternalPushTokenResolver::new(
        runtime_db.user_repository(),
        runtime_db.tenant_app_mapping_repository(),
        runtime_db.device_token_endpoint_repository().unwrap(),
        Arc::new(FixtureKey),
    ));
    let (vendor, mut captured) = tokio::sync::mpsc::unbounded_channel();
    let push_consumer = manager
        .build_event_consumer()
        .unwrap()
        .with_external_push(
            vec![Arc::new(FixtureVendor {
                capture: vendor.clone(),
                response: PushResult::Transient("HTTP 503".into()),
            })],
            tokens.clone(),
        )
        .with_external_push_failure_store(Arc::new(DieselUpdatesBackend::new(
            pool.clone(),
            Duration::from_secs(300),
        )))
        .with_plain_dm_push_pool(pool.clone());
    register_messages_with_envelope_runtime(
        &mut registry,
        pool.clone(),
        manager.clone(),
        Arc::new(mp_server::services::billing_checker::NoOpBillingChecker),
    );
    let method = ApiMethodId::ApiMessagesSend as i32;
    let meta = registry.get_meta(method).unwrap();
    assert!(meta.mutating && meta.requires_auth);
    let mut server = envelope_test_server();
    server
        .rpc_server_mut()
        .register_handler(Box::new(MessagesGetPeerDialogsHandler::new(
            runtime_db.dialog_repository(),
            runtime_db.chat_repository(),
            runtime_db.chat_participant_repository(),
            runtime_db.channel_repository(),
            runtime_db.channel_participant_repository(),
            runtime_db.message_repository(),
            runtime_db.tenant_app_mapping_repository(),
        )));
    server.rpc_server_mut().register_handler(Box::new(
        UpdatesGetStateHandler::new(manager.clone()).with_envelope_pool(pool.clone()),
    ));
    server.rpc_server_mut().register_handler(Box::new(
        UpdatesGetDifferenceHandler::new(manager).with_envelope_pool(pool),
    ));
    for handler in registry.take_handlers() {
        if handler.method_id() == method {
            server.rpc_server_mut().register_handler(handler);
        }
    }
    let connection = "send-envelope-v2";
    let (v2_tx, mut v2_pushes) = tokio::sync::mpsc::unbounded_channel();
    bind_envelope_test_transport(
        &server,
        &scope,
        GetStateTestConnection(connection, Some(v2_tx)),
        client_key,
        true,
    )
    .await;
    let legacy = AuthSessionScope {
        protocol_session_id: 22,
        ..scope.clone()
    };
    let (legacy_tx, mut legacy_pushes) = tokio::sync::mpsc::unbounded_channel();
    bind_envelope_test_transport(
        &server,
        &legacy,
        GetStateTestConnection("send-envelope-legacy", Some(legacy_tx)),
        client_key,
        false,
    )
    .await;
    let conversation = ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: 10,
        user_hi: 20,
        ..Default::default()
    };
    let envelope = |random_id, text: &str| MessageEnvelope {
        version: 1,
        conversation: Some(conversation.clone()),
        random_id,
        payload: Some(message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Text(TextContent {
                text: text.into(),
                ..Default::default()
            })),
            ..Default::default()
        })),
        ..Default::default()
    };
    let request = ApiRequest {
        request_id: 1,
        method_id: method,
        app_id: 7,
        params: MessagesSendRequest {
            envelopes: vec![envelope(51, "first"), envelope(52, "second")],
            e2ee: None,
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let send = || {
        server.dispatch_connection_request(
            connection,
            device_id,
            scope.protocol_session_id,
            request.clone(),
        )
    };
    let unsupported = server
        .dispatch_connection_request(
            "send-envelope-legacy",
            device_id,
            legacy.protocol_session_id,
            request.clone(),
        )
        .await;
    assert!(matches!(
        unsupported.result,
        Some(api_response::Result::Error(error)) if error.code == 501
    ));
    let denied = send().await;
    assert!(matches!(
        denied.result,
        Some(api_response::Result::Error(error)) if error.code == 428 && error.message.contains("SYNC_BASELINE_REQUIRED")
    ));
    let state = server
        .dispatch_connection_request(
            connection,
            device_id,
            scope.protocol_session_id,
            ApiRequest {
                request_id: 2,
                app_id: 7,
                method_id: ApiMethodId::ApiUpdatesGetstate as i32,
                ..Default::default()
            },
        )
        .await;
    assert!(state.success, "{state:?}");
    let rejected_host = server
        .dispatch_connection_request(
            connection,
            device_id,
            scope.protocol_session_id,
            ApiRequest {
                app_id: 9,
                ..request.clone()
            },
        )
        .await;
    assert!(matches!(
        rejected_host.result,
        Some(api_response::Result::Error(error)) if error.code == 403 && error.message.contains("APP_ID_MISMATCH")
    ));
    let sealed = MessageEnvelope {
        payload: Some(message_envelope::Payload::Sealed(SealedPayload {
            algorithm: "zymi.megolm.v1.aes-sha2".into(),
            sender_key: "fixture-key".into(),
            session_id: "fixture-session".into(),
            ciphertext: vec![1, 2, 3],
        })),
        ..envelope(52, "second")
    };
    for (request_id, envelopes, e2ee) in [
        (8, vec![envelope(51, "first"), sealed.clone()], None),
        (9, vec![sealed], Some(E2eeSendContext::default())),
    ] {
        let rejected = server
            .dispatch_connection_request(
                connection,
                device_id,
                scope.protocol_session_id,
                ApiRequest {
                    request_id,
                    params: MessagesSendRequest { envelopes, e2ee }.encode_to_vec(),
                    ..request.clone()
                },
            )
            .await;
        assert!(
            matches!(
                rejected.result.as_ref(),
                Some(api_response::Result::Error(error))
                    if error.code == 400 && error.message.contains("E2EE_CONVERSATION_NOT_ENCRYPTED")
            ),
            "{rejected:?}"
        );
    }
    // The original IDs must still produce new messages and contiguous PTS after either rejection.
    let decode = |response: im_protocol::protocol::ApiResponse| {
        assert!(response.success, "v2 send response: {response:?}");
        let Some(api_response::Result::Data(body)) = response.result else {
            panic!("missing v2 send response data");
        };
        MessagesSendResponse::decode(body.as_slice())
            .unwrap()
            .results
    };
    let sent = decode(send().await);
    assert!(push_consumer.consume_once_async(100).await >= 4);
    let mut reference = None;
    for _ in 0..2 {
        let (token, payload) =
            tokio::time::timeout(std::time::Duration::from_secs(1), captured.recv())
                .await
                .expect("committed incoming v2 message must reach the vendor fixture")
                .unwrap();
        assert_eq!(token, "recipient");
        assert_eq!(payload.data.len(), 3);
        assert_eq!(payload.data["type"], "im");
        assert_eq!(payload.data["unread"], "2");
        assert_eq!(payload.body.as_deref(), Some("New message"));
        let ref_text = &payload.data["session_ref"];
        assert!(ref_text.starts_with("conv_"));
        assert_eq!(ref_text.len(), 31);
        assert_eq!(reference.get_or_insert_with(|| ref_text.clone()), ref_text);
    }
    let worker_pool = diesel::r2d2::Pool::builder()
        .max_size(1)
        .build(diesel::r2d2::ConnectionManager::<PgConnection>::new(
            format!("{url}&options=-c%20role%3Dab_im_worker"),
        ))
        .unwrap();
    let worker_store = Arc::new(DieselUpdatesBackend::new(
        worker_pool,
        Duration::from_secs(300),
    ));
    let due_at = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let pending = worker_store.list_due(i64::MAX, 3).unwrap();
            if pending.len() == 2 {
                break pending
                    .into_iter()
                    .map(|job| {
                        assert_eq!(job.user_id, 20);
                        assert!(job
                            .event_id_or_msg_id
                            .as_deref()
                            .unwrap()
                            .starts_with("v2-dm:pts:"));
                        job.next_retry_at.unwrap()
                    })
                    .max()
                    .unwrap();
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both failed vendor requests must be durable");
    setup
        .batch_execute(&format!(
        "UPDATE ab_im.im_dialogs SET read_inbox_max_conv_seq=1, unread_count=1
          WHERE tenant_id='{tenant_id}' AND app_id=7 AND user_id=20 AND conversation_id='dm:10:20';"
    ))
        .unwrap();
    let worker = ExternalPushRetryWorker::new(
        worker_store,
        tokens,
        vec![Arc::new(FixtureVendor {
            capture: vendor,
            response: PushResult::Sent,
        })],
        ExternalPushRetryWorkerConfig::default(),
    )
    .with_plain_dm_push_pool(envelope_test_pool(&url));
    let retry = worker.run_once(due_at).await.unwrap();
    assert_eq!((retry.succeeded, retry.terminal), (1, 1));
    let (token, payload) = captured.try_recv().unwrap();
    assert_eq!(token, "recipient");
    assert_eq!(payload.data.len(), 3);
    assert_eq!(payload.data["type"], "im");
    assert_eq!(payload.data["unread"], "1");
    let reference = reference.unwrap();
    assert_eq!(payload.data["session_ref"], reference);
    assert_eq!(payload.body.as_deref(), Some("New message"));
    assert!(captured.try_recv().is_err());
    // Open the exact reference observed in the supplier payload through the recipient's own Wire2 login.
    let reader_key = [0x57; 32];
    let reader_scope = AuthSessionScope {
        user_id: 20,
        device_id: im_protocol::wire2::device_id_for_static_key(
            &im_protocol::wire2::keys::x25519_public(&reader_key),
        ),
        protocol_session_id: 31,
        auth_session_id: Uuid::now_v7(),
        ..scope.clone()
    };
    let reader_connection = "open-push-dialog-v2";
    bind_envelope_test_connection(&server, &reader_scope, reader_connection, reader_key, true)
        .await;
    let open_request = ApiRequest {
        request_id: 11,
        app_id: reader_scope.app_id,
        method_id: ApiMethodId::ApiMessagesGetpeerdialogs as i32,
        params: MessagesGetPeerDialogsRequest {
            peers: Vec::new(),
            session_ref: Some(reference),
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let open = |request| {
        server.dispatch_connection_request(
            reader_connection,
            reader_scope.device_id,
            reader_scope.protocol_session_id,
            request,
        )
    };
    let before_sync = open(open_request.clone()).await;
    assert!(matches!(
        before_sync.result,
        Some(api_response::Result::Error(error))
            if error.code == 428 && error.message.ends_with("SYNC_BASELINE_REQUIRED")
    ));
    let ready = open(ApiRequest {
        request_id: 12,
        app_id: reader_scope.app_id,
        method_id: ApiMethodId::ApiUpdatesGetstate as i32,
        ..Default::default()
    })
    .await;
    assert!(ready.success, "{ready:?}");
    let opened = open(ApiRequest {
        request_id: 13,
        ..open_request
    })
    .await;
    let Some(api_response::Result::Data(bytes)) = opened.result else {
        panic!("click must return the notified private conversation: {opened:?}");
    };
    let opened = MessagesGetPeerDialogsResponse::decode(bytes.as_slice()).unwrap();
    let [dialog] = opened.items.as_slice() else {
        panic!("exactly one notified conversation: {opened:?}");
    };
    assert_eq!(dialog.conversation.as_ref(), Some(&conversation));
    assert_eq!((dialog.top_conv_seq, dialog.unread_count), (2, 1));
    let first_pts = (1_i64 << 32) + 34;
    assert_eq!(
        sent.iter()
            .map(|result| (
                result.key.as_ref().unwrap().conv_seq,
                result.pts,
                result.duplicate
            ))
            .collect::<Vec<_>>(),
        [(1, first_pts, false), (2, first_pts + 1, false)]
    );
    let replay = decode(send().await);
    assert_eq!(replay.len(), sent.len());
    for (prior, duplicate) in sent.iter().zip(replay) {
        assert_eq!(duplicate.key, prior.key);
        assert_eq!(
            (duplicate.pts, duplicate.date_ms, duplicate.duplicate),
            (prior.pts, prior.date_ms, true)
        );
    }
    let initial = SyncState {
        pts: first_pts - 1,
        seq: (1_i64 << 32) + 28,
        qts: (1_i64 << 32) + 17,
        date: 0,
    };
    let reply = server
        .dispatch_connection_request(
            connection,
            device_id,
            scope.protocol_session_id,
            ApiRequest {
                request_id: 6,
                method_id: ApiMethodId::ApiUpdatesGetdifference as i32,
                app_id: scope.app_id,
                params: UpdatesGetDifferenceRequest {
                    from_state: Some(initial),
                    ..Default::default()
                }
                .encode_to_vec(),
                ..Default::default()
            },
        )
        .await;
    assert!(reply.success, "{reply:?}");
    let Some(api_response::Result::Data(raw)) = reply.result else {
        panic!("missing typed PTS difference");
    };
    let reply = UpdatesGetDifferenceResponse::decode(raw.as_slice()).unwrap();
    let Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(page)) =
        reply.result.unwrap().kind
    else {
        panic!("expected complete typed difference");
    };
    assert_eq!(reply.sync_state.unwrap().pts, first_pts + 1);
    assert_eq!(page.other_updates.len(), 2);
    assert!(page
        .other_updates
        .iter()
        .all(|update| matches!(&update.kind, Some(uk_update::Kind::UpdateMessage(_)))));
    let typed_packet = UkUpdates {
        kind: Some(im_protocol::protocol::uk_updates::Kind::Updates(
            UpdatesCtor {
                updates: page.other_updates,
                ..Default::default()
            },
        )),
    };
    assert_eq!(
        server
            .broadcast_update_to_user_for_app_with_msg_ids(
                scope.user_id,
                scope.app_id,
                typed_packet
            )
            .await
            .unwrap(),
        1,
    );
    assert!(v2_pushes.try_recv().is_ok());
    assert!(matches!(
        legacy_pushes.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty),
    ));
    let mut read_conn = envelope_test_pool(&url).get().unwrap();
    for (reader, from, out) in [(10, first_pts - 1, true), (20, 3, false)] {
        let reader_scope = AuthSessionScope {
            user_id: reader,
            ..scope.clone()
        };
        let AccountPtsDifference::Page {
            updates,
            covered_pts,
            ..
        } = read_account_pts(
            &mut read_conn,
            &reader_scope,
            from,
            Some(10),
            &UpdatesConfig::default(),
        )
        .unwrap()
        else {
            panic!("batch should be present in the reader's persistent PTS queue");
        };
        assert_eq!(covered_pts, from + 2);
        assert_eq!(updates.len(), 2);
        for (offset, update) in updates.into_iter().enumerate() {
            let Some(uk_update::Kind::UpdateMessage(update)) = update.kind else {
                panic!("expected full-width PLAIN DM update");
            };
            let message = update.message.unwrap();
            assert_eq!(update.pts, from + 1 + offset as i64);
            assert_eq!(message.out, out);
            assert_eq!(message.key, sent[offset].key);
            let accepted = message.envelope.unwrap();
            assert_eq!(
                (accepted.sender_user_id, accepted.sender_device_id),
                (10, device_id)
            );
        }
    }
    let submit = |request_id, envelopes: Vec<MessageEnvelope>| {
        server.dispatch_connection_request(
            connection,
            device_id,
            scope.protocol_session_id,
            ApiRequest {
                request_id,
                params: MessagesSendRequest {
                    envelopes,
                    e2ee: None,
                }
                .encode_to_vec(),
                ..request.clone()
            },
        )
    };
    let mut foreign_peer = envelope(99, "foreign peer");
    foreign_peer.conversation.as_mut().unwrap().user_hi = 30;
    let rejected_peer = submit(7, vec![foreign_peer]).await;
    assert!(matches!(
        rejected_peer.result,
        Some(api_response::Result::Error(error)) if error.code == 400 && error.message.contains("CONVERSATION_NOT_ALLOWED")
    ));
    for envelopes in [
        vec![envelope(51, "changed"), envelope(52, "second")],
        vec![envelope(51, "first"), envelope(53, "partial")],
    ] {
        let refused = submit(3, envelopes).await;
        let Some(api_response::Result::Error(error)) = refused.result else {
            panic!("overlapping batch should be rejected");
        };
        assert_eq!(error.code, 409);
        assert!(error.message.contains("REQUEST_CONFLICT"), "{error:?}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&error.details).unwrap(),
            serde_json::json!({"random_id":"51","conv_seq":"1"}),
        );
    }
    setup.batch_execute(
        "CREATE FUNCTION public.reject_fixture_plain_dm_update() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF NEW.app_id=7 AND NEW.user_id=20 AND NEW.pts=7 THEN
             RAISE EXCEPTION 'fixture rejected final recipient update';
           END IF;
           RETURN NEW;
         END; $$;
         CREATE TRIGGER reject_fixture_plain_dm_update BEFORE INSERT ON ab_im.pts_messages
           FOR EACH ROW EXECUTE FUNCTION public.reject_fixture_plain_dm_update();",
    ).unwrap();
    let retry_batch = || vec![envelope(53, "third"), envelope(54, "fourth")];
    let failed = submit(4, retry_batch()).await;
    assert!(
        matches!(
            failed.result.as_ref(),
            Some(api_response::Result::Error(error)) if error.code == 503
        ),
        "{failed:?}"
    );
    for (reader, from) in [(10, first_pts + 1), (20, 5)] {
        let reader_scope = AuthSessionScope {
            user_id: reader,
            ..scope.clone()
        };
        let AccountPtsDifference::Page {
            updates,
            covered_pts,
            ..
        } = read_account_pts(
            &mut read_conn,
            &reader_scope,
            from,
            Some(10),
            &UpdatesConfig::default(),
        )
        .unwrap()
        else {
            panic!("failed send should leave the PTS head readable");
        };
        assert!(updates.is_empty());
        assert_eq!(covered_pts, from);
    }
    setup
        .batch_execute("DROP TRIGGER reject_fixture_plain_dm_update ON ab_im.pts_messages;")
        .unwrap();
    let retried = decode(submit(5, retry_batch()).await);
    assert_eq!(
        retried
            .iter()
            .map(|r| (r.key.as_ref().unwrap().conv_seq, r.pts, r.duplicate))
            .collect::<Vec<_>>(),
        [(3, first_pts + 2, false), (4, first_pts + 3, false)],
    );
}

/// Opens the test pool as the restricted IM application role.
fn envelope_test_pool(url: &str) -> mp_server::db::DbPool {
    use diesel::r2d2::{ConnectionManager, Pool};

    let separator = if url.contains('?') { '&' } else { '?' };
    let app_url = format!("{url}{separator}options=-c%20role%3Dab_im_app");
    Pool::builder()
        .max_size(2)
        .connection_timeout(std::time::Duration::from_secs(3))
        .build(ConnectionManager::<PgConnection>::new(app_url))
        .unwrap()
}

/// Enables the capability in the test's Noise accept policy.
fn envelope_test_server(
) -> im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage> {
    use im_protocol::server::{
        InMemoryServerStorage, MessageServer, ServerConfig, ServerKeyManager,
    };
    use im_protocol::wire2::control::MESSAGE_ENVELOPE_V2;
    use im_protocol::wire2::session::DefaultAcceptPolicy;
    use im_protocol::wire2::ServerKeySet;

    let now = im_protocol::wire2::channel::now_us();
    let keys = ServerKeyManager::new(ServerKeySet::single_active([0x21; 32], now - 1));
    keys.set_accept_policy(Arc::new(DefaultAcceptPolicy {
        capabilities: vec![MESSAGE_ENVELOPE_V2.to_owned()],
        ..Default::default()
    }));
    MessageServer::with_key_manager(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
        keys,
    )
}

/// Establishes an actual Noise connection and binds its verified test identity.
async fn bind_envelope_test_connection(
    server: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    scope: &AuthSessionScope,
    connection_id: &'static str,
    client_key: [u8; 32],
    v2: bool,
) {
    bind_envelope_test_transport(
        server,
        scope,
        GetStateTestConnection(connection_id, None),
        client_key,
        v2,
    )
    .await;
}

/// Binds the Noise fixture with a selectable transport for capturing sealed pushes.
async fn bind_envelope_test_transport(
    server: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    scope: &AuthSessionScope,
    transport: GetStateTestConnection,
    client_key: [u8; 32],
    v2: bool,
) {
    use im_protocol::wire2::SealingConnection;

    let (_, session) = envelope_test_handshake(server, client_key, v2);
    let connection_id = transport.0;
    let sink = SealingConnection::new(transport, session.clone());
    server
        .register_device_connection(scope.device_id, sink)
        .await
        .unwrap();

    server
        .bind_authenticated_connection(
            connection_id,
            scope.device_id,
            scope.protocol_session_id,
            scope.user_id,
            scope.app_id,
            scope.auth_session_id.to_string(),
            scope.tenant_id.to_string(),
        )
        .unwrap();
    session.set_authenticated(true);
}

/// Opens the same Noise session used by the test connection before attaching login facts.
fn envelope_test_handshake(
    server: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    client_key: [u8; 32],
    v2: bool,
) -> (
    im_protocol::wire2::SessionHandle,
    im_protocol::wire2::SessionHandle,
) {
    use im_protocol::wire2::control::{ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2};
    use im_protocol::wire2::{ClientEndpoint, ClientHandshakeConfig, TransportKind};

    let now = im_protocol::wire2::channel::now_us();
    let key_manager = server.key_manager();
    let (mut client, init) = ClientEndpoint::connect(
        ClientHandshakeConfig {
            server_key: key_manager.pinned_key().unwrap(),
            app_ref: "app_test".into(),
            client_build: "envelope-postgres-test".into(),
            transport: TransportKind::Wss,
            client_static_private: client_key,
            offer: ClientOffer {
                capabilities: if v2 {
                    vec![MESSAGE_ENVELOPE_V2.to_owned()]
                } else {
                    vec![]
                },
                ..Default::default()
            },
            rekey: Default::default(),
        },
        ClientAuth::default(),
    )
    .unwrap();
    let mut endpoint = key_manager.endpoint(TransportKind::Wss);
    let (_, response) = endpoint.on_frame(&init, now).unwrap();
    let (_, finish) = client.on_frame(&response[0]).unwrap();
    endpoint.on_frame(&finish[0], now).unwrap();
    (client.session().unwrap(), endpoint.session().unwrap())
}

/// Bearer used by the test's actual Noise session and authenticated request dispatcher.
struct GetStateTestConnection(
    &'static str,
    Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>,
);

#[async_trait::async_trait]
impl im_protocol::transport::Connection for GetStateTestConnection {
    async fn send(&mut self, data: &[u8]) -> im_protocol::error::ProtocolResult<()> {
        self.1
            .as_ref()
            .expect("fixture was not configured to capture pushes")
            .send(data.to_vec())
            .map_err(|_| {
                im_protocol::error::ProtocolError::InternalError(
                    "test push receiver closed".to_owned(),
                )
            })
    }

    async fn receive(&mut self) -> im_protocol::error::ProtocolResult<Vec<u8>> {
        unreachable!("the fixture drives handshake and RPC frames directly")
    }

    async fn close(&mut self) -> im_protocol::error::ProtocolResult<()> {
        Ok(())
    }

    fn is_connected(&self) -> bool {
        true
    }

    fn connection_id(&self) -> String {
        self.0.to_owned()
    }

    fn remote_addr(&self) -> Option<String> {
        None
    }
}

/// Verifies one persisted baseline per authorization, including concurrent first sync and resume.
#[test]
fn first_sync_is_atomic_and_isolated_by_authorization() {
    let url = pg_test_db::fresh_database_url("envelope_sync_baseline");
    let mut conn = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let foreign_tenant = Uuid::now_v7();
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
          ('{tenant}', 'Inbox', 'inbox.example'), ('{foreign_tenant}', 'Other', 'other.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 7, mp_platform.uuid_v7(), 'sandbox'),
                ('{tenant}', 9, mp_platform.uuid_v7(), 'sandbox'),
                ('{foreign_tenant}', 8, mp_platform.uuid_v7(), 'sandbox');
         SET ROLE ab_im_app;"
    ))
    .unwrap();
    let first = AuthSessionScope {
        tenant_id: tenant,
        app_id: 7,
        user_id: 10,
        device_id: 11,
        protocol_session_id: 20,
        auth_session_id: Uuid::now_v7(),
    };
    let fresh_login = AuthSessionScope {
        auth_session_id: Uuid::now_v7(),
        ..first.clone()
    };
    let resumed = AuthSessionScope {
        protocol_session_id: 21,
        ..first.clone()
    };
    let other_device = AuthSessionScope {
        device_id: 12,
        ..first.clone()
    };
    let other_host = AuthSessionScope {
        app_id: 9,
        ..first.clone()
    };
    let foreign = AuthSessionScope {
        tenant_id: foreign_tenant,
        app_id: 8,
        ..first.clone()
    };
    let mismatch = AuthSessionScope {
        tenant_id: foreign_tenant,
        ..first.clone()
    };
    let invalid = AuthSessionScope {
        auth_session_id: Uuid::nil(),
        ..first.clone()
    };

    assert!(!has_sync_baseline(&mut conn, &first).unwrap());
    assert!(record_sync_baseline(&mut conn, &first).unwrap());
    assert!(has_sync_baseline(&mut conn, &resumed).unwrap());
    assert!(!record_sync_baseline(&mut conn, &resumed).unwrap());
    for independent in [&fresh_login, &other_device, &other_host, &foreign] {
        assert!(!has_sync_baseline(&mut conn, independent).unwrap());
    }
    for rejected in [&mismatch, &invalid] {
        assert!(matches!(
            has_sync_baseline(&mut conn, rejected),
            Err(RepositoryError::Validation(_))
        ));
        assert!(matches!(
            record_sync_baseline(&mut conn, rejected),
            Err(RepositoryError::Validation(_))
        ));
    }

    let auth_session = fresh_login.auth_session_id;
    conn.batch_execute(&format!(
        "BEGIN;
         SELECT set_config('ab.tenant_id', '{tenant}', true);
         INSERT INTO ab_im.im_sync_sessions
           (tenant_id, app_id, user_id, device_id, auth_session_id, created_at)
         VALUES ('{tenant}', 7, 10, 11, '{auth_session}', now() - interval '1 day');
         COMMIT;"
    ))
    .unwrap();
    assert!(!has_sync_baseline(&mut conn, &fresh_login).unwrap());
    let [mut left, mut right] = [(); 2].map(|()| {
        let mut peer = PgConnection::establish(&url).unwrap();
        peer.batch_execute("SET ROLE ab_im_app").unwrap();
        peer
    });
    let barrier = Barrier::new(2);
    let record = |peer: &mut PgConnection| {
        barrier.wait();
        record_sync_baseline(peer, &fresh_login).unwrap()
    };
    std::thread::scope(|scope| {
        let one = scope.spawn(|| record(&mut left));
        let two = scope.spawn(|| record(&mut right));
        assert_ne!(one.join().unwrap(), two.join().unwrap());
    });
    assert!(has_sync_baseline(&mut conn, &fresh_login).unwrap());
    assert!(has_sync_baseline(&mut conn, &first).unwrap());
}

/// Checks the retained floor, account/device boundaries and covered position of each page.
#[test]
fn account_state_difference_checks_floor_and_positions() {
    let url = pg_test_db::fresh_database_url("envelope_seq_page");
    let mut conn = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let foreign_tenant = Uuid::now_v7();
    let high = 1_i64 << 32;
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
          ('{tenant}', 'State', 'state.example'), ('{foreign_tenant}', 'Other', 'other.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 7, mp_platform.uuid_v7(), 'sandbox'),
                ('{tenant}', 9, mp_platform.uuid_v7(), 'sandbox'),
                ('{foreign_tenant}', 8, mp_platform.uuid_v7(), 'sandbox');
         INSERT INTO ab_im.im_state_counters (tenant_id, app_id, user_id, seq, seq_floor, entries)
         VALUES ('{tenant}', 7, 10, {high} + 9, {high} + 1, 2),
                ('{tenant}', 7, 20, {high} + 9, {high} + 1, 1),
                ('{tenant}', 9, 10, {high} + 9, {high} + 1, 1),
                ('{foreign_tenant}', 8, 10, {high} + 9, {high} + 1, 1);
         INSERT INTO ab_im.im_state_entries (tenant_id, app_id, user_id, entity_key, seq, removed, data, rev)
         VALUES ('{tenant}', 7, 10, 'dialog:pinned', {high} + 3, false, decode('1234', 'hex'), 2),
                ('{tenant}', 7, 10, 'dialog:unread', {high} + 6, true, NULL, 3),
                ('{tenant}', 7, 20, 'other-user', {high} + 5, false, NULL, 1),
                ('{tenant}', 9, 10, 'other-host', {high} + 7, false, NULL, 1),
                ('{foreign_tenant}', 8, 10, 'other-tenant', {high} + 8, false, NULL, 1);
         SET ROLE ab_im_app;"
    ))
    .unwrap();
    let account = AuthSessionScope {
        tenant_id: tenant,
        app_id: 7,
        user_id: 10,
        device_id: 11,
        protocol_session_id: 20,
        auth_session_id: Uuid::now_v7(),
    };
    assert!(matches!(
        read_account_state(&mut conn, &account, high, None),
        Ok(AccountStateDifference::TooLong { head_seq }) if head_seq == high + 9
    ));
    let AccountStateDifference::Page {
        entries,
        covered_seq,
        head_seq,
        has_more,
    } = read_account_state(&mut conn, &account, high + 1, Some(1)).unwrap()
    else {
        panic!("expected first state page");
    };
    assert_eq!(
        (covered_seq, head_seq, has_more),
        (high + 3, high + 9, true)
    );
    assert_eq!(entries.len(), 1);
    assert_eq!(
        (
            &*entries[0].entity_key,
            entries[0].seq,
            entries[0].data.as_deref(),
            entries[0].rev
        ),
        ("dialog:pinned", high + 3, Some([0x12, 0x34].as_slice()), 2)
    );

    let other_device = AuthSessionScope {
        device_id: 12,
        auth_session_id: Uuid::now_v7(),
        ..account.clone()
    };
    let AccountStateDifference::Page {
        entries,
        covered_seq,
        head_seq,
        has_more,
    } = read_account_state(&mut conn, &other_device, covered_seq, Some(0)).unwrap()
    else {
        panic!("expected the last account state page on another device");
    };
    assert_eq!(
        (covered_seq, head_seq, has_more),
        (high + 9, high + 9, false)
    );
    assert_eq!(entries.len(), 1);
    assert_eq!(
        (&*entries[0].entity_key, entries[0].seq, entries[0].rev),
        ("dialog:unread", high + 6, 3)
    );
    assert!(entries[0].removed && entries[0].data.is_none());

    for (after, limit, error) in [
        (-1, None, "PERSISTENT_TIMESTAMP_INVALID"),
        (high, Some(-1), "LIMIT_INVALID"),
        (high + 10, Some(1), "SYNC_POSITION_AHEAD"),
    ] {
        assert!(matches!(
            read_account_state(&mut conn, &account, after, limit),
            Err(RepositoryError::Validation(message)) if message == error
        ));
    }
    let empty = AuthSessionScope {
        user_id: 77,
        ..account
    };
    assert!(matches!(
        read_account_state(&mut conn, &empty, 0, None),
        Ok(AccountStateDifference::Page { entries, covered_seq: 0, head_seq: 0, has_more: false })
            if entries.is_empty()
    ));

    conn.batch_execute(&format!(
        "RESET ROLE;
         INSERT INTO ab_im.im_state_counters (tenant_id, app_id, user_id, seq, entries)
         VALUES ('{tenant}', 7, 77, 1001, 1001);
         INSERT INTO ab_im.im_state_entries (tenant_id, app_id, user_id, entity_key, seq, rev)
         SELECT '{tenant}', 7, 77, 'page:' || seq, seq, 1 FROM generate_series(1, 1001) AS seq;
         SET ROLE ab_im_app;"
    ))
    .unwrap();
    for (limit, bound) in [(None, 500), (Some(i32::MAX), 1000)] {
        assert!(matches!(
            read_account_state(&mut conn, &empty, 0, limit),
            Ok(AccountStateDifference::Page { entries, covered_seq, head_seq: 1001, has_more: true })
                if covered_seq == bound && entries.len() == bound as usize
        ));
    }
}

/// Exercises typed registration on an authenticated Wire2 connection with a restricted IM pool.
#[tokio::test]
async fn should_register_current_push_token_over_postgres_wire2() {
    use diesel::RunQueryDsl;
    use im_protocol::protocol::{
        api_response, AccountRegisterDeviceRequest, AccountRegisterDeviceResponse,
        AccountUnregisterDeviceRequest, AccountUnregisterDeviceResponse, ApiMethodId, ApiRequest,
    };
    use im_protocol::wire2::{
        control::{error_code, Status},
        Fields, WireMessage,
    };
    use mp_server::messaging::{
        device_token_handlers::register_postgres_device_token_handlers,
        gateway::{rate_limiter::RateLimitConfig, GatewayAuditLogger, MethodRegistry, RateLimiter},
    };
    use mp_server::repository::{
        diesel_impl::DieselDeviceTokenEndpointRepository, DeviceTokenEndpointOwnerScope,
        DeviceTokenEndpointRepository, DeviceTokenOwnerRelation,
    };
    use mp_server::services::device_token_envelope::{
        DeviceTokenEnvelopeKeyError, DeviceTokenEnvelopeKeyProvider,
    };

    struct FixtureKey;

    impl DeviceTokenEnvelopeKeyProvider for FixtureKey {
        /// Returns an ephemeral key for encrypted test endpoints.
        fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
            Ok((1, [91; 32]))
        }

        /// Opens version one for idempotent registration.
        fn resolve_key(&self, version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
            (version == 1)
                .then_some([91; 32])
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }
    }

    let static_key = [0x5d; 32];
    let device_id = im_protocol::wire2::device_id_for_static_key(
        &im_protocol::wire2::keys::x25519_public(&static_key),
    );
    let (url, tenant_id, _) = first_sync_fixture("wire2_device_token", device_id);
    let scope = AuthSessionScope {
        tenant_id,
        app_id: 7,
        user_id: 10,
        device_id,
        protocol_session_id: 417,
        auth_session_id: Uuid::now_v7(),
    };
    let mut admin = PgConnection::establish(&url).unwrap();
    admin.batch_execute(&format!(
        "INSERT INTO public.auth_refresh_sessions
          (token_hash, token_prefix, tenant_id, app_id, user_id, device_id,
           protocol_session_id, auth_session_id, expires_at)
         VALUES ('push-fixture', 'push-fixture', '{}', {}, {}, {}, {}, '{}', now() + interval '1 hour')",
        scope.tenant_id, scope.app_id, scope.user_id, scope.device_id, scope.protocol_session_id, scope.auth_session_id,
    )).unwrap();
    let pool = envelope_test_pool(&url);
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    assert!(register_postgres_device_token_handlers(
        &mut registry,
        pool.clone(),
        Arc::new(FixtureKey),
    ));
    assert!(
        diesel::sql_query("SELECT token_hash FROM public.auth_refresh_sessions")
            .execute(&mut pool.get().unwrap())
            .is_err(),
        "scoped authorization must not grant direct access to refresh session material",
    );
    let endpoints = DieselDeviceTokenEndpointRepository::new(pool);
    let owner = |user_id| DeviceTokenEndpointOwnerScope {
        tenant_id,
        app_id: scope.app_id,
        owner: DeviceTokenOwnerRelation { user_id, device_id },
    };
    let method = ApiMethodId::ApiAccountRegisterdevice as i32;
    assert!(registry.get_meta(method).unwrap().requires_auth);
    let mut server = envelope_test_server();
    for handler in registry.take_handlers() {
        server.rpc_server_mut().register_handler(handler);
    }
    let connection = "device-token-wire2";
    bind_envelope_test_connection(&server, &scope, connection, static_key, true).await;
    let request = ApiRequest {
        request_id: 1,
        method_id: method,
        app_id: scope.app_id,
        params: AccountRegisterDeviceRequest {
            token_type: 2,
            token: "first-push-token".into(),
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let (guest, pending) = envelope_test_handshake(&server, [0x5e; 32], true);
    let guest_request = WireMessage::new(
        Fields::Request {
            request_id: 1,
            method_id: method as u32,
            deadline_ms: 10_000,
        },
        request.params.clone(),
    );
    let frames = guest.seal(&guest_request).unwrap();
    let blocked = pending.open(&frames[0]).unwrap();
    assert!(
        blocked.messages.is_empty(),
        "pending Wire2 frames never reach the registrar"
    );
    let refusal = guest.open(&blocked.outbound[0]).unwrap();
    assert_eq!(refusal.messages.len(), 1);
    assert_eq!(
        refusal.messages[0].fields,
        Fields::Error {
            request_id: 1,
            method_id: method as u32
        }
    );
    let status = Status::decode(refusal.messages[0].body.as_slice()).unwrap();
    assert_eq!(
        (status.code, status.safe_message.as_str()),
        (error_code::AUTH_REQUIRED, "REQ_AUTH_REQUIRED")
    );
    assert!(endpoints
        .list_for_owner(&owner(scope.user_id))
        .await
        .unwrap()
        .is_empty());
    let dispatch = |request| {
        server.dispatch_connection_request(
            connection,
            scope.device_id,
            scope.protocol_session_id,
            request,
        )
    };
    let retry = ApiRequest {
        request_id: 2,
        ..request.clone()
    };
    let response = server
        .dispatch_connection_request(
            connection,
            scope.device_id,
            scope.protocol_session_id,
            request,
        )
        .await;
    let Some(api_response::Result::Data(bytes)) = response.result else {
        panic!("a verified Wire2 login should register the current endpoint: {response:?}");
    };
    let result = AccountRegisterDeviceResponse::decode(bytes.as_slice()).unwrap();
    assert!(result.result);
    assert_eq!(result.endpoint_version, Some(1));
    let first = endpoints
        .list_for_owner(&owner(scope.user_id))
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(first.owner_snapshot, [owner(scope.user_id).owner].into());
    assert_eq!(first.token_key_version, 1);
    assert!(!first
        .encrypted_token
        .windows("first-push-token".len())
        .any(|bytes| bytes == b"first-push-token"));

    let repeated = dispatch(retry).await;
    let Some(api_response::Result::Data(bytes)) = repeated.result else {
        panic!("same plaintext reuses the registered version: {repeated:?}");
    };
    assert_eq!(
        AccountRegisterDeviceResponse::decode(bytes.as_slice())
            .unwrap()
            .endpoint_version,
        Some(1)
    );

    let sibling = AuthSessionScope {
        user_id: 20,
        protocol_session_id: 418,
        auth_session_id: Uuid::now_v7(),
        ..scope.clone()
    };
    admin.batch_execute(&format!(
        "INSERT INTO public.auth_refresh_sessions
          (token_hash, token_prefix, tenant_id, app_id, user_id, device_id,
           protocol_session_id, auth_session_id, expires_at)
         VALUES ('push-sibling', 'push-sibling', '{}', {}, {}, {}, {}, '{}', now() + interval '1 hour')",
        sibling.tenant_id, sibling.app_id, sibling.user_id, sibling.device_id, sibling.protocol_session_id, sibling.auth_session_id,
    )).unwrap();

    let register_current = |request_id, claimed_owner| ApiRequest {
        request_id,
        method_id: method,
        app_id: scope.app_id,
        params: AccountRegisterDeviceRequest {
            token_type: 2,
            token: "second-push-token".into(),
            other_uids: vec![claimed_owner],
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let forbidden = dispatch(register_current(3, 999)).await;
    assert!(matches!(
        forbidden.result, Some(api_response::Result::Error(error))
            if error.code == 403 && error.message.ends_with("DEVICE_TOKEN_OWNER_PROOF_INVALID")
    ));
    assert!(endpoints.find(&first.key).await.unwrap().is_some());

    let rotated = dispatch(register_current(4, sibling.user_id)).await;
    let Some(api_response::Result::Data(bytes)) = rotated.result else {
        panic!("rotation must accept a server-verified sibling: {rotated:?}");
    };
    let rotated = AccountRegisterDeviceResponse::decode(bytes.as_slice()).unwrap();
    assert!(endpoints.find(&first.key).await.unwrap().is_none());
    let current = endpoints
        .list_for_owner(&owner(scope.user_id))
        .await
        .unwrap();
    let [current] = current.as_slice() else {
        panic!("exactly one current token");
    };
    assert_eq!(
        current.owner_snapshot,
        [owner(scope.user_id).owner, owner(sibling.user_id).owner].into()
    );
    assert_eq!(rotated.endpoint_version, Some(current.version));

    let mixed_register = dispatch(ApiRequest {
        request_id: 30,
        method_id: method,
        app_id: scope.app_id,
        params: AccountRegisterDeviceRequest {
            token_type: 2,
            token: "second-push-token".into(),
            other_uids: vec![sibling.user_id],
            use_verified_device_owners: true,
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    })
    .await;
    assert!(matches!(
        mixed_register.result, Some(api_response::Result::Error(error)) if error.code == 403
    ));
    let mixed_unregister = dispatch(ApiRequest {
        request_id: 31,
        method_id: ApiMethodId::ApiAccountUnregisterdevice as i32,
        app_id: scope.app_id,
        params: AccountUnregisterDeviceRequest {
            expected_version: Some(current.version),
            unregister_current_device: true,
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    })
    .await;
    assert!(matches!(
        mixed_unregister.result, Some(api_response::Result::Error(error)) if error.code == 400
    ));
    assert_eq!(
        endpoints.find(&current.key).await.unwrap().unwrap().version,
        current.version
    );

    let unregister = |request_id, other_uid, expected_version| ApiRequest {
        request_id,
        method_id: ApiMethodId::ApiAccountUnregisterdevice as i32,
        app_id: scope.app_id,
        params: AccountUnregisterDeviceRequest {
            token_type: 2,
            token: "second-push-token".into(),
            other_uids: vec![other_uid],
            expected_version,
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let removed = dispatch(unregister(5, sibling.user_id, rotated.endpoint_version)).await;
    let Some(api_response::Result::Data(bytes)) = removed.result else {
        panic!("restricted removal must delete the caller owner relation: {removed:?}");
    };
    assert!(
        AccountUnregisterDeviceResponse::decode(bytes.as_slice())
            .unwrap()
            .result
    );
    assert!(endpoints
        .list_for_owner(&owner(scope.user_id))
        .await
        .unwrap()
        .is_empty());
    let remaining = endpoints.find(&current.key).await.unwrap().unwrap();
    assert_eq!(
        remaining.owner_snapshot,
        [owner(sibling.user_id).owner].into()
    );
    let sibling_connection = "device-token-wire2-sibling";
    bind_envelope_test_connection(&server, &sibling, sibling_connection, static_key, true).await;
    let removed = server
        .dispatch_connection_request(
            sibling_connection,
            sibling.device_id,
            sibling.protocol_session_id,
            unregister(6, scope.user_id, Some(remaining.version)),
        )
        .await;
    let Some(api_response::Result::Data(bytes)) = removed.result else {
        panic!("last authorized owner removes the endpoint: {removed:?}");
    };
    assert!(
        AccountUnregisterDeviceResponse::decode(bytes.as_slice())
            .unwrap()
            .result
    );
    assert!(endpoints.find(&current.key).await.unwrap().is_none());

    admin
        .batch_execute(&format!(
        "UPDATE public.auth_refresh_sessions SET revoked_at = now() WHERE auth_session_id = '{}'",
        scope.auth_session_id
    ))
        .unwrap();
    let revoked = dispatch(register_current(7, sibling.user_id)).await;
    assert!(matches!(
        revoked.result, Some(api_response::Result::Error(error))
            if error.message.contains("authorization session inactive")
    ));
    assert!(endpoints.find(&current.key).await.unwrap().is_none());
}
