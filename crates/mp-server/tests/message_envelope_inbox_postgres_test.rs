#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::{Connection, PgConnection};
use im_protocol::protocol::{message_envelope, qts_entry, MessageEnvelope, SealedPayload};
use mp_server::repository::diesel_impl::envelope_inbox::read_device_inbox;
use mp_server::repository::{AuthSessionScope, RepositoryError};
use prost::Message;
use uuid::Uuid;

/// Checks pagination through qts gaps and rejects fallback across tenant or device boundaries.
#[test]
fn inbox_page_is_scoped_and_advances_to_the_captured_head() {
    let url = pg_test_db::fresh_database_url("envelope_qts_page");
    let mut conn = PgConnection::establish(&url).expect("connect to throwaway PostgreSQL");
    let tenant = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    let high = 1_i64 << 32;
    let scope = AuthSessionScope {
        tenant_id: tenant,
        app_id: 7,
        user_id: 10,
        device_id: 11,
        protocol_session_id: 19,
        auth_session_id: Uuid::now_v7(),
    };
    let envelope = MessageEnvelope {
        version: 1,
        sender_user_id: 10,
        sender_device_id: 12,
        random_id: 17,
        mentioned_user_ids: vec![10],
        payload: Some(message_envelope::Payload::Sealed(SealedPayload {
            ciphertext: vec![1, 2],
            ..Default::default()
        })),
        ..Default::default()
    };
    let envelope_bytes = hex::encode(envelope.encode_to_vec());
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain) VALUES
         ('{tenant}', 'Inbox', 'inbox.example'), ('{other_tenant}', 'Other', 'other.example');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 7, mp_platform.uuid_v7(), 'sandbox'),
                ('{tenant}', 9, mp_platform.uuid_v7(), 'sandbox'),
                ('{other_tenant}', 8, mp_platform.uuid_v7(), 'sandbox');
         INSERT INTO ab_im.im_device_qts (tenant_id, app_id, user_id, device_id, last_qts)
         VALUES ('{tenant}', 7, 10, 11, {high} + 9), ('{tenant}', 7, 10, 12, {high} + 9),
                ('{tenant}', 9, 10, 11, {high} + 9), ('{other_tenant}', 8, 10, 11, {high} + 9);
         INSERT INTO ab_im.im_qts_entries (tenant_id, app_id, user_id, device_id, qts, kind, gap, date_ms, expires_at)
         VALUES ('{tenant}', 7, 10, 11, {high} + 1, 3, decode('0801', 'hex'), 101, now() + '1 day'::interval),
                ('{tenant}', 7, 10, 11, {high} + 5, 3, decode('0802', 'hex'), 102, now() + '1 day'::interval),
                ('{tenant}', 7, 10, 12, {high} + 2, 3, decode('0803', 'hex'), 103, now() + '1 day'::interval),
                ('{tenant}', 9, 10, 11, {high} + 3, 3, decode('0803', 'hex'), 104, now() + '1 day'::interval),
                ('{other_tenant}', 8, 10, 11, {high} + 4, 3, decode('0803', 'hex'), 105, now() + '1 day'::interval);
         WITH payloads AS (
             INSERT INTO ab_im.im_qts_payloads (
                 tenant_id, app_id, kind, sender_user_id, sender_device_id, txn_id, event_type,
                 conversation_id, conv_seq, random_id, relation_kind, body, date_ms, expires_at
             ) VALUES
                 ('{tenant}', 7, 2, 12, 21, 'txn-12', 'opaque', NULL, NULL, NULL, NULL,
                  decode('010203', 'hex'), 106, now() + '1 day'::interval),
                 ('{tenant}', 7, 1, 10, 12, NULL, NULL, 'dm:10:12', 23, 17, 0,
                  decode('{envelope_bytes}', 'hex'), 107, now() + '1 day'::interval),
                 ('{tenant}', 7, 4, 0, 0, NULL, 'inventory', NULL, NULL, NULL, NULL,
                  decode('04', 'hex'), 108, now() + '1 day'::interval)
             RETURNING kind, payload_id, date_ms
         )
         INSERT INTO ab_im.im_qts_entries
             (tenant_id, app_id, user_id, device_id, qts, kind, payload_id, date_ms, expires_at)
         SELECT '{tenant}', 7, 10, 11, {high} + date_ms - 100, kind, payload_id, date_ms, now() + '1 day'::interval
         FROM payloads;
         SET ROLE ab_im_app;"
    ))
    .expect("seed independent apps and devices");

    let first = read_device_inbox(&mut conn, &scope, high, 1).expect("first page");
    assert_eq!(first.head_qts, high + 9);
    assert_eq!(first.covered_qts, high + 1);
    assert!(first.has_more);
    assert_eq!(first.entries.len(), 1);
    let [entry] = first.entries.as_slice() else {
        unreachable!();
    };
    assert_eq!((entry.qts, entry.date_ms), (high + 1, 101));
    assert!(matches!(&entry.kind, Some(qts_entry::Kind::Gap(gap)) if gap.reason == 1));

    let last = read_device_inbox(&mut conn, &scope, first.covered_qts, 0).expect("last page");
    assert!(!last.has_more);
    assert_eq!(last.covered_qts, high + 9);
    assert_eq!(
        last.entries.iter().map(|e| e.qts).collect::<Vec<_>>(),
        [high + 5, high + 6, high + 7, high + 8]
    );
    let Some(qts_entry::Kind::ToDevice(device)) = last.entries[1].kind.as_ref() else {
        panic!("expected to-device payload");
    };
    assert_eq!((device.sender_user_id, device.sender_device_id), (12, 21));
    assert_eq!((&*device.event_type, &*device.txn_id), ("opaque", "txn-12"));
    assert_eq!(device.content, [1, 2, 3]);
    let Some(qts_entry::Kind::Message(message)) = last.entries[2].kind.as_ref() else {
        panic!("expected sealed message delivery");
    };
    assert_eq!(message.envelope, Some(envelope));
    assert!(message.out && message.mentioned);
    let key = message.key.as_ref().unwrap();
    assert_eq!(
        (key.conv_seq, key.author_user_id, key.random_id),
        (23, 10, 17)
    );
    let Some(qts_entry::Kind::DeviceUpdate(update)) = last.entries[3].kind.as_ref() else {
        panic!("expected device update");
    };
    assert_eq!(update.r#type, "inventory");
    assert_eq!(update.data, [4]);
    let finished = read_device_inbox(&mut conn, &scope, last.covered_qts, 500).expect("same head");
    assert!(finished.entries.is_empty());
    assert_eq!(finished.covered_qts, high + 9);

    for (after, limit) in [(-1, 1), (0, -1), (high + 10, 1)] {
        assert!(matches!(
            read_device_inbox(&mut conn, &scope, after, limit),
            Err(RepositoryError::Validation(_))
        ));
    }
    let wrong_tenant = AuthSessionScope {
        tenant_id: other_tenant,
        ..scope.clone()
    };
    assert!(matches!(
        read_device_inbox(&mut conn, &wrong_tenant, 0, 1),
        Err(RepositoryError::Validation(_))
    ));
    let unknown_device = AuthSessionScope {
        device_id: 15,
        ..scope
    };
    let empty = read_device_inbox(&mut conn, &unknown_device, 0, 1).expect("empty device");
    assert!(empty.entries.is_empty());
    assert_eq!((empty.head_qts, empty.covered_qts), (0, 0));

    let full_device = AuthSessionScope {
        device_id: 16,
        ..unknown_device
    };
    conn.batch_execute(&format!(
        "RESET ROLE;
         INSERT INTO ab_im.im_device_qts (tenant_id, app_id, user_id, device_id, last_qts)
         VALUES ('{tenant}', 7, 10, 16, 501);
         INSERT INTO ab_im.im_qts_entries
           (tenant_id, app_id, user_id, device_id, qts, kind, gap, date_ms, expires_at)
         SELECT '{tenant}', 7, 10, 16, qts, 3, decode('0801', 'hex'), 101, now() + '1 day'::interval
         FROM generate_series(1, 501) AS qts;
         UPDATE ab_im.im_qts_entries SET gap = decode('ff', 'hex')
         WHERE tenant_id = '{tenant}' AND app_id = 7 AND user_id = 10 AND device_id = 16 AND qts = 501;
         SET ROLE ab_im_app;"
    ))
    .expect("seed a full page followed by a corrupt row");
    let default_page = read_device_inbox(&mut conn, &full_device, 0, 0).expect("default page");
    assert_eq!(default_page.entries.len(), 100);
    let capped = read_device_inbox(&mut conn, &full_device, 0, i32::MAX).expect("clamped page");
    assert_eq!(capped.entries.len(), 500);
    assert!(capped.has_more);
    assert_eq!((capped.covered_qts, capped.head_qts), (500, 501));
    assert!(matches!(
        read_device_inbox(&mut conn, &full_device, capped.covered_qts, 1),
        Err(RepositoryError::Serialization(_))
    ));
}
