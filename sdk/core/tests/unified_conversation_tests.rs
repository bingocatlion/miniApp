// SDK P2P is disabled by default (cargo feature `p2p`, user decision 2026-10-27).
#![cfg(feature = "p2p")]
use mp_sdk_core::{
    conversations::{
        list_unified_conversations, UnifiedConversationPeerType, UnifiedConversationSource,
    },
    p2p::{MemoryP2pStorage, P2pConversationSummary, P2pPeerType},
    MemorySdkStorage, MessagingMessage as Message, SdkStorage,
};

#[tokio::test]
async fn unified_conversations_merge_im_and_p2p_sessions_for_app_layer() {
    let sdk_storage = MemorySdkStorage::new_with_app_id(7);
    let p2p_storage = MemoryP2pStorage::new(7);

    sdk_storage
        .store_message(&Message {
            id: 1,
            from_user: 100,
            to_user: 200,
            content: "old outbound".to_string(),
            timestamp: 100,
            message_type: 1,
            is_read: true,
        })
        .await
        .expect("store old im message");
    sdk_storage
        .store_message(&Message {
            id: 2,
            from_user: 200,
            to_user: 100,
            content: "latest inbound".to_string(),
            timestamp: 300,
            message_type: 1,
            is_read: false,
        })
        .await
        .expect("store latest im message");
    p2p_storage
        .upsert_p2p_conversation(P2pConversationSummary {
            app_id: 7,
            account_id: 100,
            conversation_id: "p2p:private:300".to_string(),
            peer_type: P2pPeerType::Private,
            peer_account_id: 300,
            latest_trace_id: "p2p-trace-1".to_string(),
            latest_created_at: 500,
            updated_at: 500,
            unread_count: 2,
        })
        .await
        .expect("store p2p conversation");

    let conversations = list_unified_conversations(&sdk_storage, &p2p_storage, 100, 100)
        .await
        .expect("list unified conversations");

    assert_eq!(conversations.len(), 2);
    assert_eq!(conversations[0].source, UnifiedConversationSource::P2p);
    assert_eq!(
        conversations[0].peer_type,
        UnifiedConversationPeerType::P2pPrivate
    );
    assert_eq!(conversations[0].conversation_id, "p2p:private:300");
    assert_eq!(conversations[0].unread_count, 2);

    assert_eq!(conversations[1].source, UnifiedConversationSource::Im);
    assert_eq!(
        conversations[1].peer_type,
        UnifiedConversationPeerType::ImPrivate
    );
    assert_eq!(conversations[1].conversation_id, "im:private:200");
    assert_eq!(conversations[1].peer_account_id, 200);
    assert_eq!(conversations[1].latest_message_id, Some(2));
    assert_eq!(conversations[1].unread_count, 1);
}
