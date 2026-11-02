// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
#![cfg(not(target_arch = "wasm32"))]

use mp_sdk_core::{
    p2p::{
        storage::{P2pMailboxCursorStore, P2pMessageStore},
        P2pConversationSummary, P2pMailboxCursor, P2pMessageRecord, P2pPeerType,
    },
    storage::{RedbSdkStorage, RusqliteSdkStorage},
};
use tempfile::tempdir;

fn sample_message(app_id: i64, trace_id: &str, created_at: i64) -> P2pMessageRecord {
    P2pMessageRecord {
        app_id,
        conversation_id: "p2p:private:200".to_string(),
        peer_type: P2pPeerType::Private,
        trace_id: trace_id.to_string(),
        sender_account_id: 100,
        sender_device_id: 1001,
        target_account_id: 200,
        target_device_id: 2001,
        payload_type: 1,
        route: 2,
        encrypted_payload: format!("ciphertext-{trace_id}").into_bytes(),
        encrypted_file_refs: vec![format!("file-ref-{trace_id}")],
        created_at,
        received_at: created_at + 10,
        ttl_seconds: 86_400,
    }
}

fn sample_conversation(app_id: i64, unread_count: u32, updated_at: i64) -> P2pConversationSummary {
    P2pConversationSummary {
        app_id,
        account_id: 100,
        conversation_id: "p2p:private:200".to_string(),
        peer_type: P2pPeerType::Private,
        peer_account_id: 200,
        latest_trace_id: "trace-new".to_string(),
        latest_created_at: updated_at - 10,
        updated_at,
        unread_count,
    }
}

async fn assert_p2p_message_store_roundtrip<S>(storage: &S, app_id: i64)
where
    S: P2pMessageStore,
{
    storage
        .store_p2p_message(sample_message(app_id, "trace-old", 100))
        .await
        .expect("store old p2p message");
    storage
        .store_p2p_message(sample_message(app_id, "trace-new", 300))
        .await
        .expect("store new p2p message");
    storage
        .upsert_p2p_conversation(sample_conversation(app_id, 1, 300))
        .await
        .expect("insert p2p conversation");
    storage
        .upsert_p2p_conversation(sample_conversation(app_id, 2, 500))
        .await
        .expect("refresh p2p conversation");

    let messages = storage
        .list_p2p_messages_by_conversation(100, "p2p:private:200", 10)
        .await
        .expect("list p2p messages");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].trace_id, "trace-new");
    assert_eq!(messages[1].trace_id, "trace-old");
    assert_eq!(messages[0].encrypted_file_refs, vec!["file-ref-trace-new"]);

    let limited = storage
        .list_p2p_messages_by_conversation(100, "p2p:private:200", 1)
        .await
        .expect("list limited p2p messages");
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].trace_id, "trace-new");

    let conversations = storage
        .list_p2p_conversations(100, Some(P2pPeerType::Private))
        .await
        .expect("list p2p conversations");
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0].conversation_id, "p2p:private:200");
    assert_eq!(conversations[0].latest_trace_id, "trace-new");
    assert_eq!(conversations[0].unread_count, 3);
}

async fn assert_mailbox_cursor_store_roundtrip<S>(storage: &S, app_id: i64)
where
    S: P2pMailboxCursorStore,
{
    storage
        .upsert_mailbox_cursor(P2pMailboxCursor {
            app_id,
            account_id: 100,
            device_id: 1001,
            pulled_count: 2,
            acked_count: 1,
            updated_at: 300,
        })
        .await
        .expect("insert p2p mailbox cursor");
    storage
        .upsert_mailbox_cursor(P2pMailboxCursor {
            app_id,
            account_id: 100,
            device_id: 1001,
            pulled_count: 5,
            acked_count: 5,
            updated_at: 500,
        })
        .await
        .expect("refresh p2p mailbox cursor");

    let cursor = storage
        .get_mailbox_cursor(100, 1001)
        .await
        .expect("get p2p mailbox cursor")
        .expect("cursor exists");
    assert_eq!(cursor.app_id, app_id);
    assert_eq!(cursor.account_id, 100);
    assert_eq!(cursor.device_id, 1001);
    assert_eq!(cursor.pulled_count, 5);
    assert_eq!(cursor.acked_count, 5);
    assert_eq!(cursor.updated_at, 500);
}

#[tokio::test]
async fn rusqlite_p2p_message_store_persists_and_isolates_by_app_id() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("p2p_messages.sqlite");
    let path = db_path.to_string_lossy();

    let app7 = RusqliteSdkStorage::new_with_app_id(path.as_ref(), 7)
        .await
        .expect("create app7 rusqlite storage");
    assert_p2p_message_store_roundtrip(&app7, 7).await;
    assert_mailbox_cursor_store_roundtrip(&app7, 7).await;

    let app8 = RusqliteSdkStorage::new_with_app_id(path.as_ref(), 8)
        .await
        .expect("create app8 rusqlite storage");
    assert!(app8
        .list_p2p_messages_by_conversation(100, "p2p:private:200", 10)
        .await
        .expect("list app8 messages")
        .is_empty());
    assert!(app8
        .list_p2p_conversations(100, None)
        .await
        .expect("list app8 conversations")
        .is_empty());
    assert!(app8
        .get_mailbox_cursor(100, 1001)
        .await
        .expect("get app8 cursor")
        .is_none());
}

#[tokio::test]
async fn redb_p2p_message_store_persists_and_isolates_by_app_id() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("p2p_messages.redb");
    let path = db_path.to_string_lossy();

    {
        let app7 =
            RedbSdkStorage::new_with_app_id(path.as_ref(), 7).expect("create app7 redb storage");
        assert_p2p_message_store_roundtrip(&app7, 7).await;
        assert_mailbox_cursor_store_roundtrip(&app7, 7).await;
    }

    {
        let app7_reopened =
            RedbSdkStorage::new_with_app_id(path.as_ref(), 7).expect("reopen app7 redb storage");
        let persisted = app7_reopened
            .list_p2p_conversations(100, None)
            .await
            .expect("list persisted redb conversations");
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].unread_count, 3);
        let cursor = app7_reopened
            .get_mailbox_cursor(100, 1001)
            .await
            .expect("get persisted redb mailbox cursor")
            .expect("persisted cursor exists");
        assert_eq!(cursor.pulled_count, 5);
    }

    let app8 = RedbSdkStorage::new_with_app_id(path.as_ref(), 8).expect("create app8 redb storage");
    assert!(app8
        .list_p2p_messages_by_conversation(100, "p2p:private:200", 10)
        .await
        .expect("list app8 messages")
        .is_empty());
    assert!(app8
        .list_p2p_conversations(100, None)
        .await
        .expect("list app8 conversations")
        .is_empty());
    assert!(app8
        .get_mailbox_cursor(100, 1001)
        .await
        .expect("get app8 cursor")
        .is_none());
}
