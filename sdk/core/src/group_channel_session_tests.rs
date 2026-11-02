//! 群组/频道 Session 离线黄金向量单测
//!
//! 验证 GroupSession、ChannelSession 的核心逻辑在无网络条件下的行为一致性。
//! wasm 与 native 共享此测试文件（wasm 下跳过需要 tokio 的测试）。

#[cfg(test)]
mod golden_vector_tests {
    use crate::group_channel_session::*;

    // ========================================================================
    // 同步逻辑黄金向量（wasm + native 均可运行）
    // ========================================================================

    #[test]
    fn gv_admin_rights_bitmask_all() {
        let all = ChatAdminRights::all();
        // 期望: bits 0,1,2,3,4,5,7,8,9 均被设置
        let expected: i64 = (1 << 0)
            | (1 << 1)
            | (1 << 2)
            | (1 << 3)
            | (1 << 4)
            | (1 << 5)
            | (1 << 7)
            | (1 << 8)
            | (1 << 9);
        assert_eq!(all.to_bitmask(), expected, "all rights bitmask mismatch");
    }

    #[test]
    fn gv_admin_rights_bitmask_empty() {
        let empty = ChatAdminRights::default();
        assert_eq!(empty.to_bitmask(), 0);
    }

    #[test]
    fn gv_admin_rights_bitmask_single() {
        let mut rights = ChatAdminRights::default();
        rights.ban_users = true;
        assert_eq!(rights.to_bitmask(), 1 << 4);
    }

    #[test]
    fn gv_slowmode_all_values() {
        let cases: &[(SlowMode, i32)] = &[
            (SlowMode::Off, 0),
            (SlowMode::Seconds10, 10),
            (SlowMode::Seconds30, 30),
            (SlowMode::Seconds60, 60),
            (SlowMode::Minutes5, 300),
            (SlowMode::Minutes15, 900),
            (SlowMode::Hour1, 3600),
        ];
        for &(mode, expected_secs) in cases {
            assert_eq!(mode.to_seconds(), expected_secs, "slowmode {:?}", mode);
            assert_eq!(
                SlowMode::from_seconds(expected_secs),
                mode,
                "from_seconds({})",
                expected_secs
            );
        }
    }

    #[test]
    fn gv_slowmode_unknown_maps_to_off() {
        assert_eq!(SlowMode::from_seconds(42), SlowMode::Off);
        assert_eq!(SlowMode::from_seconds(-1), SlowMode::Off);
        assert_eq!(SlowMode::from_seconds(999999), SlowMode::Off);
    }

    #[test]
    fn gv_group_session_initial_state() {
        let g = GroupSession::new(100, 42, "Test Group".into(), 15);
        assert_eq!(g.chat_id(), 100);
        assert_eq!(g.title(), "Test Group");
        assert_eq!(g.participant_count(), 15);
        assert!(!g.should_migrate_to_channel());
    }

    #[test]
    fn gv_group_migration_boundary() {
        // 200 人: 不迁移
        let g200 = GroupSession::new(1, 42, "G".into(), 200);
        assert!(!g200.should_migrate_to_channel());

        // 201 人: 迁移
        let g201 = GroupSession::new(1, 42, "G".into(), 201);
        assert!(g201.should_migrate_to_channel());
    }

    #[test]
    fn gv_channel_session_initial_state() {
        let c = ChannelSession::new(200, 42, 12345, "My Channel".into(), true);
        assert_eq!(c.channel_id(), 200);
        assert_eq!(c.title(), "My Channel");
        assert!(c.is_megagroup());
        assert!(!c.forum_enabled());
        assert_eq!(c.slowmode(), SlowMode::Off);
        assert_eq!(c.participant_count(), 0);
    }

    #[test]
    fn gv_channel_broadcast_not_megagroup() {
        let c = ChannelSession::new(300, 42, 0, "Broadcast".into(), false);
        assert!(!c.is_megagroup());
    }

    #[test]
    fn gv_peer_session_group_variant() {
        let g = GroupSession::new(10, 42, "Chat".into(), 5);
        let session = PeerSession::Group(g);
        assert!(!session.is_channel());
        assert_eq!(session.title(), "Chat");
        assert_eq!(session.participant_count(), 5);

        let peer = session.peer_id();
        assert_eq!(peer.peer_type, PeerType::Chat);
        assert_eq!(peer.id, 10);
    }

    #[test]
    fn gv_peer_session_channel_variant() {
        let c = ChannelSession::new(20, 42, 99, "Channel".into(), false);
        let session = PeerSession::Channel(c);
        assert!(session.is_channel());
        assert_eq!(session.title(), "Channel");

        let peer = session.peer_id();
        assert_eq!(peer.peer_type, PeerType::Channel);
        assert_eq!(peer.id, 20);
        assert_eq!(peer.access_hash, 99);
    }

    #[test]
    fn gv_peer_type_serialization() {
        // 确保 PeerType 的 JSON 序列化稳定
        let json = serde_json::to_string(&PeerType::Chat).unwrap();
        assert_eq!(json, "\"Chat\"");

        let json = serde_json::to_string(&PeerType::Channel).unwrap();
        assert_eq!(json, "\"Channel\"");

        let json = serde_json::to_string(&PeerType::User).unwrap();
        assert_eq!(json, "\"User\"");
    }

    #[test]
    fn gv_peer_id_serialization() {
        let peer = PeerId {
            peer_type: PeerType::Channel,
            id: 12345,
            access_hash: 67890,
        };
        let json = serde_json::to_string(&peer).unwrap();
        let deser: PeerId = serde_json::from_str(&json).unwrap();
        assert_eq!(deser.peer_type, PeerType::Channel);
        assert_eq!(deser.id, 12345);
        assert_eq!(deser.access_hash, 67890);
    }

    // ========================================================================
    // 异步逻辑黄金向量（需要 tokio runtime）
    // ========================================================================

    #[tokio::test]
    async fn gv_group_send_empty_rejected() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        assert!(g.send_message("").await.is_err());
    }

    #[tokio::test]
    async fn gv_group_send_returns_message_id() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        let id = g.send_message("hello").await.unwrap();
        assert!(id > 0, "message id should be positive");
    }

    #[tokio::test]
    async fn gv_group_invite_at_capacity() {
        let mut g = GroupSession::new(1, 42, "G".into(), 200);
        let result = g.invite_user(999).await;
        assert!(result.is_err(), "should reject invite at capacity 200");
    }

    #[tokio::test]
    async fn gv_group_invite_increments_count() {
        let mut g = GroupSession::new(1, 42, "G".into(), 10);
        g.invite_user(999).await.unwrap();
        assert_eq!(g.participant_count(), 11);
    }

    #[tokio::test]
    async fn gv_group_remove_decrements_count() {
        let mut g = GroupSession::new(1, 42, "G".into(), 10);
        g.remove_user(999).await.unwrap();
        assert_eq!(g.participant_count(), 9);
    }

    #[tokio::test]
    async fn gv_group_remove_floor_at_zero() {
        let mut g = GroupSession::new(1, 42, "G".into(), 0);
        g.remove_user(999).await.unwrap();
        assert_eq!(g.participant_count(), 0);
    }

    #[tokio::test]
    async fn gv_group_edit_title() {
        let mut g = GroupSession::new(1, 42, "Old".into(), 5);
        g.edit_title("New Title").await.unwrap();
        assert_eq!(g.title(), "New Title");
    }

    #[tokio::test]
    async fn gv_group_edit_title_empty_rejected() {
        let mut g = GroupSession::new(1, 42, "G".into(), 5);
        assert!(g.edit_title("  ").await.is_err());
    }

    #[tokio::test]
    async fn gv_group_recall_within_window() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        let sent_at = crate::time::utc_now() - chrono::Duration::seconds(60);
        assert!(g.recall_message(100, sent_at).await.is_ok());
    }

    #[tokio::test]
    async fn gv_group_recall_expired() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        let sent_at = crate::time::utc_now() - chrono::Duration::seconds(121);
        let err = g.recall_message(100, sent_at).await.unwrap_err();
        assert!(
            format!("{:?}", err).contains("2 minute"),
            "expected 2 minute window error, got: {:?}",
            err
        );
    }

    #[tokio::test]
    async fn gv_group_recall_boundary_120s() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        // 恰好 120 秒应该成功（<= 120）
        let sent_at = crate::time::utc_now() - chrono::Duration::seconds(119);
        assert!(g.recall_message(100, sent_at).await.is_ok());
    }

    #[tokio::test]
    async fn gv_group_pin_unpin() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        assert!(g.pin_message(1, false, false).await.is_ok()); // pin
        assert!(g.pin_message(1, true, true).await.is_ok()); // unpin silently
    }

    #[tokio::test]
    async fn gv_group_edit_message_empty_rejected() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        assert!(g.edit_message(1, "").await.is_err());
    }

    #[tokio::test]
    async fn gv_group_delete_messages_empty_rejected() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        assert!(g.delete_messages(&[], false).await.is_err());
    }

    #[tokio::test]
    async fn gv_group_send_reaction_helpers() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        assert!(g.send_reaction(1, &["👍", "🔥"], true, true).await.is_ok());
        assert!(g.send_reaction(0, &["👍"], false, false).await.is_err());
        assert!(g.send_reaction(1, &["  "], false, false).await.is_err());
    }

    // ---- Channel tests ----

    #[tokio::test]
    async fn gv_channel_send_empty_rejected() {
        let c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(c.send_message("").await.is_err());
    }

    #[tokio::test]
    async fn gv_channel_join_increments() {
        let mut c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert_eq!(c.participant_count(), 0);
        c.join().await.unwrap();
        assert_eq!(c.participant_count(), 1);
    }

    #[tokio::test]
    async fn gv_channel_leave_decrements() {
        let mut c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        c.join().await.unwrap();
        c.leave().await.unwrap();
        assert_eq!(c.participant_count(), 0);
    }

    #[tokio::test]
    async fn gv_channel_edit_title() {
        let mut c = ChannelSession::new(1, 42, 0, "Old".into(), true);
        c.edit_title("New").await.unwrap();
        assert_eq!(c.title(), "New");
    }

    #[tokio::test]
    async fn gv_channel_edit_title_empty_rejected() {
        let mut c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(c.edit_title("").await.is_err());
    }

    #[tokio::test]
    async fn gv_channel_invite_users() {
        let mut c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        c.invite_users(&[1, 2, 3]).await.unwrap();
        assert_eq!(c.participant_count(), 3);
    }

    #[tokio::test]
    async fn gv_channel_invite_empty_rejected() {
        let mut c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(c.invite_users(&[]).await.is_err());
    }

    #[tokio::test]
    async fn gv_channel_slowmode_megagroup_only() {
        let mut broadcast = ChannelSession::new(1, 42, 0, "B".into(), false);
        assert!(broadcast.set_slowmode(SlowMode::Seconds30).await.is_err());

        let mut mega = ChannelSession::new(2, 42, 0, "M".into(), true);
        mega.set_slowmode(SlowMode::Minutes5).await.unwrap();
        assert_eq!(mega.slowmode(), SlowMode::Minutes5);
    }

    #[tokio::test]
    async fn gv_channel_forum_megagroup_only() {
        let mut broadcast = ChannelSession::new(1, 42, 0, "B".into(), false);
        assert!(broadcast.toggle_forum(true).await.is_err());

        let mut mega = ChannelSession::new(2, 42, 0, "M".into(), true);
        mega.toggle_forum(true).await.unwrap();
        assert!(mega.forum_enabled());
        mega.toggle_forum(false).await.unwrap();
        assert!(!mega.forum_enabled());
    }

    #[tokio::test]
    async fn gv_channel_recall_normal_user_expired() {
        let c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        let sent_at = crate::time::utc_now() - chrono::Duration::seconds(121);
        assert!(c.recall_message(100, sent_at, false).await.is_err());
    }

    #[tokio::test]
    async fn gv_channel_recall_admin_bypass() {
        let c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        let sent_at = crate::time::utc_now() - chrono::Duration::seconds(600);
        assert!(c.recall_message(100, sent_at, true).await.is_ok());
    }

    #[tokio::test]
    async fn gv_channel_pin_forum_topic_requires_forum() {
        let c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(!c.forum_enabled());
        assert!(c.pin_forum_topic(1).await.is_err());
    }

    #[tokio::test]
    async fn gv_channel_delete_messages_empty_rejected() {
        let c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(c.delete_messages(&[]).await.is_err());
    }

    #[tokio::test]
    async fn gv_channel_read_and_ack_helpers() {
        let c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(c.read_history(100).await.is_ok());
        assert!(c.read_message_contents(&[1, 2]).await.is_ok());
        assert!(c.received_messages(100).await.is_ok());
    }

    #[tokio::test]
    async fn gv_channel_send_reaction_helpers() {
        let c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(c.send_reaction(9, &["❤️"], false, true).await.is_ok());
        assert!(c.send_reaction(0, &["❤️"], false, false).await.is_err());
        assert!(c.send_reaction(9, &[""], false, false).await.is_err());
    }

    #[tokio::test]
    async fn gv_channel_forum_helpers_require_forum() {
        let c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(c.create_forum_topic("Topic", None, None).await.is_err());
        assert!(c.get_forum_topics(10, None, 0, 0, 0).await.is_err());
        assert!(c.get_forum_topics_by_id(&[1]).await.is_err());
    }

    #[tokio::test]
    async fn gv_channel_forum_helpers_happy_path() {
        let mut c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        c.toggle_forum(true).await.unwrap();

        assert!(c
            .create_forum_topic("Topic", Some(0x00ff00), None)
            .await
            .is_ok());
        assert!(c
            .edit_forum_topic(1, Some("Topic2"), None, None, None)
            .await
            .is_ok());
        assert!(c.get_forum_topics(20, Some("topic"), 0, 0, 0).await.is_ok());
        assert!(c.get_forum_topics_by_id(&[1, 2]).await.is_ok());
        assert!(c.delete_forum_topic_history(1).await.is_ok());
        assert!(c.pin_forum_topic(1).await.is_ok());
        assert!(c.unpin_forum_topic(1).await.is_ok());
    }

    // ---- PeerSession unified interface ----

    #[tokio::test]
    async fn gv_peer_session_send_group() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        let session = PeerSession::Group(g);
        let id = session
            .send_message("hello from peer session")
            .await
            .unwrap();
        assert!(id > 0);
    }

    #[tokio::test]
    async fn gv_peer_session_send_channel() {
        let c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        let session = PeerSession::Channel(c);
        let id = session
            .send_message("hello from peer session")
            .await
            .unwrap();
        assert!(id > 0);
    }

    #[tokio::test]
    async fn gv_peer_session_forum_group_rejected() {
        let g = GroupSession::new(1, 42, "G".into(), 5);
        let session = PeerSession::Group(g);
        assert!(session
            .create_forum_topic("Topic", None, None)
            .await
            .is_err());
        assert!(session.get_forum_topics(10, None, 0, 0, 0).await.is_err());
        assert!(session.get_forum_topics_by_id(&[1]).await.is_err());
        assert!(session
            .edit_forum_topic(1, Some("Topic2"), None, None, None)
            .await
            .is_err());
        assert!(session.delete_forum_topic_history(1).await.is_err());
        assert!(session.pin_forum_topic(1).await.is_err());
        assert!(session.unpin_forum_topic(1).await.is_err());
    }

    #[tokio::test]
    async fn gv_peer_session_forum_channel_happy_path() {
        let mut c = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        c.toggle_forum(true).await.unwrap();
        let session = PeerSession::Channel(c);

        assert!(session
            .create_forum_topic("Topic", None, None)
            .await
            .is_ok());
        assert!(session.get_forum_topics(10, None, 0, 0, 0).await.is_ok());
        assert!(session.get_forum_topics_by_id(&[1]).await.is_ok());
        assert!(session
            .edit_forum_topic(1, Some("Topic2"), None, None, None)
            .await
            .is_ok());
        assert!(session.delete_forum_topic_history(1).await.is_ok());
        assert!(session.pin_forum_topic(1).await.is_ok());
        assert!(session.unpin_forum_topic(1).await.is_ok());
    }

    #[tokio::test]
    async fn gv_peer_session_send_reaction_unified() {
        let group = PeerSession::Group(GroupSession::new(1, 42, "G".into(), 5));
        assert!(group.send_reaction(3, &["👍"], false, false).await.is_ok());

        let channel = PeerSession::Channel(ChannelSession::new(2, 42, 0, "C".into(), true));
        assert!(channel.send_reaction(4, &["🔥"], true, true).await.is_ok());
    }
}
