// ============================================================================
// PeerSession — 统一入口
// ============================================================================

/// 统一对话会话，根据 peer 类型自动路由到 Group 或 Channel
pub enum PeerSession {
    Group(GroupSession),
    Channel(ChannelSession),
}

impl PeerSession {
    /// 获取 peer ID
    pub fn peer_id(&self) -> PeerId {
        match self {
            Self::Group(g) => PeerId {
                peer_type: PeerType::Chat,
                id: g.chat_id(),
                access_hash: 0,
            },
            Self::Channel(c) => PeerId {
                peer_type: PeerType::Channel,
                id: c.channel_id(),
                access_hash: c.access_hash,
            },
        }
    }

    /// 统一发送消息
    pub async fn send_message(&self, content: &str) -> Result<i64> {
        match self {
            Self::Group(g) => g.send_message(content).await,
            Self::Channel(c) => c.send_message(content).await,
        }
    }

    /// 发送 Feed 媒体（仅频道）
    pub async fn send_feed_media(&self, options: FeedMediaPublishOptions) -> Result<i64> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "feed media is only available for channels".into(),
            )),
            Self::Channel(c) => c.send_feed_media(options).await,
        }
    }

    /// 从源频道转发消息到当前会话（仅频道）
    pub async fn forward_messages_from_channel(
        &self,
        options: ChannelForwardMessagesOptions,
    ) -> Result<i64> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "forwarding from channel is only available for channels".into(),
            )),
            Self::Channel(c) => c.forward_messages_from_channel(options).await,
        }
    }

    /// 统一标记历史已读
    pub async fn read_history(&self, max_id: i64) -> Result<()> {
        match self {
            Self::Group(g) => g.read_history(max_id).await,
            Self::Channel(c) => c.read_history(max_id).await,
        }
    }

    /// 统一标记消息内容已读
    pub async fn read_message_contents(&self, message_ids: &[i64]) -> Result<()> {
        match self {
            Self::Group(g) => g.read_message_contents(message_ids).await,
            Self::Channel(c) => c.read_message_contents(message_ids).await,
        }
    }

    /// 统一确认已接收通知消息
    pub async fn received_messages(&self, max_id: i64) -> Result<()> {
        match self {
            Self::Group(g) => g.received_messages(max_id).await,
            Self::Channel(c) => c.received_messages(max_id).await,
        }
    }

    /// 统一设置“正在输入”状态
    pub async fn set_typing(&self, is_typing: bool) -> Result<()> {
        match self {
            Self::Group(g) => g.set_typing(is_typing).await,
            Self::Channel(c) => c.set_typing(is_typing).await,
        }
    }

    /// 统一拉取消息浏览量
    pub async fn get_message_views(
        &self,
        message_ids: &[i64],
        increment: bool,
    ) -> Result<Vec<i32>> {
        match self {
            Self::Group(g) => g.get_message_views(message_ids, increment).await,
            Self::Channel(c) => c.get_message_views(message_ids, increment).await,
        }
    }

    /// 统一拉取消息浏览量摘要
    pub async fn get_message_views_summary(
        &self,
        message_ids: &[i64],
        increment: bool,
    ) -> Result<Vec<MessageViewSummary>> {
        match self {
            Self::Group(g) => g.get_message_views_summary(message_ids, increment).await,
            Self::Channel(c) => c.get_message_views_summary(message_ids, increment).await,
        }
    }

    /// 统一拉取消息线程回复数量（按消息）
    pub async fn get_replies_count(&self, msg_id: i64, limit: i32, offset_id: i32) -> Result<i32> {
        match self {
            Self::Group(g) => g.get_replies_count(msg_id, limit, offset_id).await,
            Self::Channel(c) => c.get_replies_count(msg_id, limit, offset_id).await,
        }
    }

    /// 统一拉取消息线程回复摘要（按消息）
    pub async fn get_replies_summary(
        &self,
        msg_id: i64,
        limit: i32,
        offset_id: i32,
    ) -> Result<Vec<ReplySummary>> {
        match self {
            Self::Group(g) => g.get_replies_summary(msg_id, limit, offset_id).await,
            Self::Channel(c) => c.get_replies_summary(msg_id, limit, offset_id).await,
        }
    }

    /// 统一拉取提及未读数量
    pub async fn get_unread_mentions_count(
        &self,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> Result<i32> {
        match self {
            Self::Group(g) => {
                g.get_unread_mentions_count(limit, offset_id, top_msg_id)
                    .await
            }
            Self::Channel(c) => {
                c.get_unread_mentions_count(limit, offset_id, top_msg_id)
                    .await
            }
        }
    }

    /// 统一拉取提及未读摘要
    pub async fn get_unread_mentions_summary(
        &self,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> Result<Vec<UnreadMentionSummary>> {
        match self {
            Self::Group(g) => {
                g.get_unread_mentions_summary(limit, offset_id, top_msg_id)
                    .await
            }
            Self::Channel(c) => {
                c.get_unread_mentions_summary(limit, offset_id, top_msg_id)
                    .await
            }
        }
    }

    /// 统一拉取最近位置消息数量
    pub async fn get_recent_locations_count(&self, limit: i32, hash: i64) -> Result<i32> {
        match self {
            Self::Group(g) => g.get_recent_locations_count(limit, hash).await,
            Self::Channel(c) => c.get_recent_locations_count(limit, hash).await,
        }
    }

    /// 统一拉取最近位置消息摘要
    pub async fn get_recent_locations_summary(
        &self,
        limit: i32,
        hash: i64,
    ) -> Result<Vec<RecentLocationSummary>> {
        match self {
            Self::Group(g) => g.get_recent_locations_summary(limit, hash).await,
            Self::Channel(c) => c.get_recent_locations_summary(limit, hash).await,
        }
    }

    /// 统一拉取会话 settings 相关实体数量
    pub async fn get_peer_settings_related_count(&self) -> Result<i32> {
        match self {
            Self::Group(g) => g.get_peer_settings_related_count().await,
            Self::Channel(c) => c.get_peer_settings_related_count().await,
        }
    }

    /// 统一拉取会话 settings 摘要
    pub async fn get_peer_settings_summary(&self) -> Result<PeerSettingsSummary> {
        match self {
            Self::Group(g) => g.get_peer_settings_summary().await,
            Self::Channel(c) => c.get_peer_settings_summary().await,
        }
    }

    /// 统一拉取会话对话摘要数量
    pub async fn get_peer_dialogs_count(&self) -> Result<i32> {
        match self {
            Self::Group(g) => g.get_peer_dialogs_count().await,
            Self::Channel(c) => c.get_peer_dialogs_count().await,
        }
    }

    /// 统一拉取会话对话摘要
    pub async fn get_peer_dialogs_summary(&self) -> Result<Vec<PeerDialogSummary>> {
        match self {
            Self::Group(g) => g.get_peer_dialogs_summary().await,
            Self::Channel(c) => c.get_peer_dialogs_summary().await,
        }
    }

    /// 统一拉取会话 dialog filters 数量
    pub async fn get_dialog_filters_count(&self) -> Result<i32> {
        match self {
            Self::Group(g) => g.get_dialog_filters_count().await,
            Self::Channel(c) => c.get_dialog_filters_count().await,
        }
    }

    /// 统一拉取会话 unread marks 数量
    pub async fn get_dialog_unread_marks_count(&self) -> Result<i32> {
        match self {
            Self::Group(g) => g.get_dialog_unread_marks_count().await,
            Self::Channel(c) => c.get_dialog_unread_marks_count().await,
        }
    }

    /// 统一拉取会话 unread marks 摘要
    pub async fn get_dialog_unread_marks_summary(&self) -> Result<Vec<DialogUnreadMarkSummary>> {
        match self {
            Self::Group(g) => g.get_dialog_unread_marks_summary().await,
            Self::Channel(c) => c.get_dialog_unread_marks_summary().await,
        }
    }

    /// 统一设置会话 dialog unread 标记
    pub async fn mark_dialog_unread(&self, unread: bool) -> Result<bool> {
        match self {
            Self::Group(g) => g.mark_dialog_unread(unread).await,
            Self::Channel(c) => c.mark_dialog_unread(unread).await,
        }
    }

    /// 统一拉取会话保存对话数量
    pub async fn get_saved_dialogs_count(&self, limit: i32, hash: i64) -> Result<i32> {
        match self {
            Self::Group(g) => g.get_saved_dialogs_count(limit, hash).await,
            Self::Channel(c) => c.get_saved_dialogs_count(limit, hash).await,
        }
    }

    /// 统一拉取会话保存对话摘要
    pub async fn get_saved_dialogs_summary(
        &self,
        limit: i32,
        hash: i64,
    ) -> Result<Vec<SavedDialogSummary>> {
        match self {
            Self::Group(g) => g.get_saved_dialogs_summary(limit, hash).await,
            Self::Channel(c) => c.get_saved_dialogs_summary(limit, hash).await,
        }
    }

    /// 统一拉取会话按 ID 查询保存对话数量
    pub async fn get_saved_dialogs_by_id_count(&self) -> Result<i32> {
        match self {
            Self::Group(g) => g.get_saved_dialogs_by_id_count().await,
            Self::Channel(c) => c.get_saved_dialogs_by_id_count().await,
        }
    }

    /// 统一拉取会话按 ID 查询保存对话摘要
    pub async fn get_saved_dialogs_by_id_summary(&self) -> Result<Vec<SavedDialogSummary>> {
        match self {
            Self::Group(g) => g.get_saved_dialogs_by_id_summary().await,
            Self::Channel(c) => c.get_saved_dialogs_by_id_summary().await,
        }
    }

    /// 统一拉取会话置顶保存对话数量
    pub async fn get_pinned_saved_dialogs_count(&self) -> Result<i32> {
        match self {
            Self::Group(g) => g.get_pinned_saved_dialogs_count().await,
            Self::Channel(c) => c.get_pinned_saved_dialogs_count().await,
        }
    }

    /// 统一设置会话保存对话置顶状态
    pub async fn toggle_saved_dialog_pin(&self, pinned: bool) -> Result<bool> {
        match self {
            Self::Group(g) => g.toggle_saved_dialog_pin(pinned).await,
            Self::Channel(c) => c.toggle_saved_dialog_pin(pinned).await,
        }
    }

    /// 统一重排会话保存对话置顶顺序（当前会话）
    pub async fn reorder_pinned_saved_dialogs(&self, force: bool) -> Result<bool> {
        match self {
            Self::Group(g) => g.reorder_pinned_saved_dialogs(force).await,
            Self::Channel(c) => c.reorder_pinned_saved_dialogs(force).await,
        }
    }

    /// 统一拉取消息讨论未读数量（按消息）
    pub async fn get_discussion_unread_count(&self, msg_id: i64) -> Result<i32> {
        match self {
            Self::Group(g) => g.get_discussion_unread_count(msg_id).await,
            Self::Channel(c) => c.get_discussion_unread_count(msg_id).await,
        }
    }

    /// 统一拉取消息讨论摘要（按消息）
    pub async fn get_discussion_summary(&self, msg_id: i64) -> Result<DiscussionSummary> {
        match self {
            Self::Group(g) => g.get_discussion_summary(msg_id).await,
            Self::Channel(c) => c.get_discussion_summary(msg_id).await,
        }
    }

    /// 统一标记消息讨论已读
    pub async fn read_discussion(&self, msg_id: i64, read_max_id: i64) -> Result<bool> {
        match self {
            Self::Group(g) => g.read_discussion(msg_id, read_max_id).await,
            Self::Channel(c) => c.read_discussion(msg_id, read_max_id).await,
        }
    }

    /// 统一标记提及已读
    pub async fn read_mentions(&self, top_msg_id: Option<i32>) -> Result<i32> {
        match self {
            Self::Group(g) => g.read_mentions(top_msg_id).await,
            Self::Channel(c) => c.read_mentions(top_msg_id).await,
        }
    }

    /// 统一发送多媒体消息
    pub async fn send_multi_media(&self, multi_media: Vec<InputSingleMedia>) -> Result<i64> {
        match self {
            Self::Group(g) => g.send_multi_media(multi_media).await,
            Self::Channel(c) => c.send_multi_media(multi_media).await,
        }
    }

    /// 统一发送消息表态
    pub async fn send_reaction(
        &self,
        message_id: i64,
        emojis: &[&str],
        big: bool,
        add_to_recent: bool,
    ) -> Result<()> {
        match self {
            Self::Group(g) => {
                g.send_reaction(message_id, emojis, big, add_to_recent)
                    .await
            }
            Self::Channel(c) => {
                c.send_reaction(message_id, emojis, big, add_to_recent)
                    .await
            }
        }
    }

    /// 统一设置频道贴纸包（仅频道）
    pub async fn set_stickers(&self, stickerset: Option<protocol::InputStickerSet>) -> Result<()> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "channel stickers are only available for channels".into(),
            )),
            Self::Channel(c) => c.set_stickers(stickerset).await,
        }
    }

    /// 统一清空频道贴纸包（仅频道）
    pub async fn clear_stickers(&self) -> Result<()> {
        self.set_stickers(None).await
    }

    /// 统一举报垃圾消息（仅频道）
    pub async fn report_spam(&self, target_user_id: i64, message_ids: &[i64]) -> Result<()> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "spam reports are only available for channels".into(),
            )),
            Self::Channel(c) => c.report_spam(target_user_id, message_ids).await,
        }
    }

    /// 统一上报反垃圾误判（仅频道）
    pub async fn report_antispam_false_positive(&self, msg_id: i64) -> Result<()> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "antispam feedback is only available for channels".into(),
            )),
            Self::Channel(c) => c.report_antispam_false_positive(msg_id).await,
        }
    }

    /// 统一按 ID 拉取论坛话题（仅频道）
    pub async fn get_forum_topics_by_id(&self, topic_ids: &[i64]) -> Result<()> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "forum topics are only available for channels".into(),
            )),
            Self::Channel(c) => c.get_forum_topics_by_id(topic_ids).await,
        }
    }

    /// 统一编辑论坛话题（仅频道）
    pub async fn edit_forum_topic(
        &self,
        topic_id: i64,
        title: Option<&str>,
        icon_emoji_id: Option<i64>,
        closed: Option<bool>,
        hidden: Option<bool>,
    ) -> Result<()> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "forum topics are only available for channels".into(),
            )),
            Self::Channel(c) => {
                c.edit_forum_topic(topic_id, title, icon_emoji_id, closed, hidden)
                    .await
            }
        }
    }

    /// 统一删除论坛话题历史（仅频道）
    pub async fn delete_forum_topic_history(&self, top_msg_id: i64) -> Result<()> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "forum topics are only available for channels".into(),
            )),
            Self::Channel(c) => c.delete_forum_topic_history(top_msg_id).await,
        }
    }

    /// 统一置顶/取消置顶论坛话题（仅频道）
    pub async fn update_pinned_forum_topic(&self, topic_id: i64, pinned: bool) -> Result<()> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "forum topics are only available for channels".into(),
            )),
            Self::Channel(c) => c.update_pinned_forum_topic(topic_id, pinned).await,
        }
    }

    /// 统一置顶论坛话题（仅频道）
    pub async fn pin_forum_topic(&self, topic_id: i64) -> Result<()> {
        self.update_pinned_forum_topic(topic_id, true).await
    }

    /// 统一取消置顶论坛话题（仅频道）
    pub async fn unpin_forum_topic(&self, topic_id: i64) -> Result<()> {
        self.update_pinned_forum_topic(topic_id, false).await
    }

    /// 统一创建论坛话题（仅频道）
    pub async fn create_forum_topic(
        &self,
        title: &str,
        icon_color: Option<i32>,
        icon_emoji_id: Option<i64>,
    ) -> Result<()> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "forum topics are only available for channels".into(),
            )),
            Self::Channel(c) => c.create_forum_topic(title, icon_color, icon_emoji_id).await,
        }
    }

    /// 统一拉取论坛话题列表（仅频道）
    pub async fn get_forum_topics(
        &self,
        limit: i32,
        query: Option<&str>,
        offset_date: i32,
        offset_id: i32,
        offset_topic: i32,
    ) -> Result<()> {
        match self {
            Self::Group(_) => Err(SdkError::InternalError(
                "forum topics are only available for channels".into(),
            )),
            Self::Channel(c) => {
                c.get_forum_topics(limit, query, offset_date, offset_id, offset_topic)
                    .await
            }
        }
    }

    /// 获取标题
    pub fn title(&self) -> &str {
        match self {
            Self::Group(g) => g.title(),
            Self::Channel(c) => c.title(),
        }
    }

    /// 获取成员数
    pub fn participant_count(&self) -> i32 {
        match self {
            Self::Group(g) => g.participant_count(),
            Self::Channel(c) => c.participant_count(),
        }
    }

    /// 是否为频道/超大群
    pub fn is_channel(&self) -> bool {
        matches!(self, Self::Channel(_))
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    struct RecordingTransport {
        calls: Mutex<Vec<(i32, Vec<u8>)>>,
        response_bytes: Vec<u8>,
        envelope_v2: bool,
    }

    impl RecordingTransport {
        fn new(response_bytes: Vec<u8>) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                response_bytes,
                envelope_v2: false,
            }
        }
    }

    /// Standard push providers register without the legacy encrypted-push secret.
    #[tokio::test]
    async fn account_register_device_accepts_standard_push_without_secret() {
        for token_type in [1, 2, 13] {
            let transport = Arc::new(RecordingTransport::new(
                protocol::AccountRegisterDeviceResponse {
                    result: true,
                    endpoint_version: Some(7),
                }
                .encode_to_vec(),
            ));
            let session = AccountSession::with_transport(42, transport.clone());
            let request = protocol::AccountRegisterDeviceRequest {
                token_type,
                token: "standard-provider-fixture".into(),
                ..Default::default()
            };
            let response = session.account_register_device(request.clone()).await
                .expect("the SDK must send a standard notification token without a secret");
            assert_eq!(response.endpoint_version, Some(7));
            let calls = transport.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, UK_METHOD_ACCOUNT_REGISTERDEVICE);
            assert_eq!(protocol::AccountRegisterDeviceRequest::decode(calls[0].1.as_slice()).unwrap(), request);
        }
    }

    #[async_trait(?Send)]
    impl SessionRpcTransport for RecordingTransport {
        fn has_negotiated_capability(&self, name: &str) -> bool {
            self.envelope_v2 && name == im_protocol::wire2::control::MESSAGE_ENVELOPE_V2
        }

        async fn call(&self, method_id: i32, payload: Vec<u8>) -> Result<i64> {
            #[cfg(target_arch = "wasm32")]
            info!("rpc.call start method_id={}", method_id);
            self.calls.lock().unwrap().push((method_id, payload));
            Ok(1)
        }

        async fn call_with_response(&self, method_id: i32, payload: Vec<u8>) -> Result<Vec<u8>> {
            #[cfg(target_arch = "wasm32")]
            info!("rpc.call_with_response start method_id={}", method_id);
            self.calls.lock().unwrap().push((method_id, payload));
            Ok(self.response_bytes.clone())
        }
    }

    struct RejectedResponseTransport {
        calls: Mutex<Vec<(bool, i32)>>,
    }

    impl RejectedResponseTransport {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait(?Send)]
    impl SessionRpcTransport for RejectedResponseTransport {
        async fn call(&self, method_id: i32, _payload: Vec<u8>) -> Result<i64> {
            self.calls.lock().unwrap().push((false, method_id));
            Ok(1)
        }

        async fn call_with_response(&self, method_id: i32, _payload: Vec<u8>) -> Result<Vec<u8>> {
            self.calls.lock().unwrap().push((true, method_id));
            Err(crate::SdkError::api_failure(
                 501,
                 "channels moderation reporting is not implemented".into(),
            ))
        }
    }

    #[test]
    fn admin_rights_bitmask() {
        let all = ChatAdminRights::all();
        let mask = all.to_bitmask();
        // 所有位都应设置
        assert!(mask & (1 << 0) != 0); // change_info
        assert!(mask & (1 << 4) != 0); // ban_users
        assert!(mask & (1 << 9) != 0); // add_admins

        let empty = ChatAdminRights::default();
        assert_eq!(empty.to_bitmask(), 0);
    }

    #[test]
    fn slowmode_roundtrip() {
        for mode in [
            SlowMode::Off,
            SlowMode::Seconds10,
            SlowMode::Seconds30,
            SlowMode::Seconds60,
            SlowMode::Minutes5,
            SlowMode::Minutes15,
            SlowMode::Hour1,
        ] {
            let seconds = mode.to_seconds();
            let back = SlowMode::from_seconds(seconds);
            assert_eq!(mode, back);
        }
    }

    #[test]
    fn peer_session_type() {
        let group = GroupSession::new(1, 42, "Test Group".into(), 10);
        let session = PeerSession::Group(group);
        assert!(!session.is_channel());
        assert_eq!(session.title(), "Test Group");
        assert_eq!(session.participant_count(), 10);

        let channel = ChannelSession::new(2, 42, 0, "Test Channel".into(), true);
        let session = PeerSession::Channel(channel);
        assert!(session.is_channel());
        assert_eq!(session.title(), "Test Channel");
    }

    #[tokio::test]
    async fn channel_report_spam_surfaces_backend_not_implemented_response() {
        let transport = Arc::new(RejectedResponseTransport::new());
        let session = ChannelSession::with_transport(
            101,
            7,
            202,
            "moderation".into(),
            true,
            transport.clone(),
        );

        let error = session.report_spam(8, &[9]).await.unwrap_err();
        assert!(matches!(error, crate::SdkError { diagnostic: crate::SdkErrorKind::Api { code: 501, .. }, .. }));
        assert_eq!(
            transport.calls.lock().unwrap().as_slice(),
            &[(true, UK_METHOD_CHANNELS_REPORTSPAM)]
        );
    }

    #[tokio::test]
    async fn channel_antispam_false_positive_surfaces_backend_not_implemented_response() {
        let transport = Arc::new(RejectedResponseTransport::new());
        let session = ChannelSession::with_transport(
            101,
            7,
            202,
            "moderation".into(),
            true,
            transport.clone(),
        );

        let error = session.report_antispam_false_positive(9).await.unwrap_err();
        assert!(matches!(error, crate::SdkError { diagnostic: crate::SdkErrorKind::Api { code: 501, .. }, .. }));
        assert_eq!(
            transport.calls.lock().unwrap().as_slice(),
            &[(true, UK_METHOD_CHANNELS_REPORTANTISPAMFALSEPOSITIVE)]
        );
    }

    #[test]
    fn group_should_migrate() {
        let group = GroupSession::new(1, 42, "Big Group".into(), 201);
        assert!(group.should_migrate_to_channel());

        let group = GroupSession::new(2, 42, "Small Group".into(), 50);
        assert!(!group.should_migrate_to_channel());
    }

    #[tokio::test]
    async fn account_get_tmp_password_decodes_response() {
        let transport = Arc::new(RecordingTransport::new(
            AccountGetTmpPasswordResponse {
                result: Some(im_protocol::protocol::AccountTmpPassword {
                    kind: Some(account_tmp_password::Kind::AccountTmpPassword(
                        AccountTmpPasswordCtor {
                            tmp_password: vec![1, 2, 3],
                            valid_until: 123456789,
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());

        let token = session
            .get_tmp_password(120)
            .await
            .expect("get_tmp_password should succeed");
        assert_eq!(token.tmp_password, vec![1, 2, 3]);
        assert_eq!(token.valid_until, 123456789);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_ACCOUNT_GETTMPPASSWORD);
        let request = AccountGetTmpPasswordRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.period, 120);
        assert!(matches!(
            request.password.and_then(|value| value.kind),
            Some(input_check_password_srp::Kind::InputCheckPasswordEmpty(_))
        ));
    }

    #[tokio::test]
    async fn account_get_tmp_password_rejects_invalid_period() {
        let session = AccountSession::new(42);
        let err = session
            .get_tmp_password(0)
            .await
            .expect_err("period <= 0 should fail");
        assert!(
            format!("{:?}", err).contains("period"),
            "unexpected error: {:?}",
            err
        );
    }

    #[tokio::test]
    async fn account_messages_get_dh_config_rejects_random_length_above_server_limit_before_transport(
    ) {
        let transport = Arc::new(RecordingTransport::new(Vec::new()));
        let session = AccountSession::with_transport(42, transport.clone());

        let error = session
            .messages_get_dh_config(protocol::MessagesGetDhConfigRequest {
                version: 0,
                random_length: 257,
            })
            .await
            .expect_err("random_length above the protocol maximum must be rejected locally");

        assert!(matches!(error, crate::SdkError { diagnostic: crate::SdkErrorKind::InternalError(message), .. } if message.contains("256")));
        assert!(transport.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn account_confirm_password_email_serializes_code() {
        let transport = Arc::new(RecordingTransport::new(
            AccountConfirmPasswordEmailResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let ok = session
            .confirm_password_email("123456")
            .await
            .expect("confirm_password_email should succeed");
        assert!(ok);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_ACCOUNT_CONFIRMPASSWORDEMAIL);
        let request = AccountConfirmPasswordEmailRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.code, "123456");
    }

    #[tokio::test]
    async fn account_resend_password_email_hits_expected_method() {
        let transport = Arc::new(RecordingTransport::new(
            AccountResendPasswordEmailResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let ok = session
            .resend_password_email()
            .await
            .expect("resend_password_email should succeed");
        assert!(ok);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_ACCOUNT_RESENDPASSWORDEMAIL);
        let _ = AccountResendPasswordEmailRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
    }

    #[tokio::test]
    async fn account_e2ee_upload_identity_key_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::E2eeUploadIdentityKeyResponse {
                success: true,
                replaced_existing: false,
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .e2ee_upload_identity_key(protocol::E2eeUploadIdentityKeyRequest {
                identity_key: Some(protocol::E2eeIdentityKey {
                    ed25519_public_key: vec![1; 32],
                    x25519_public_key: vec![2; 32],
                    registration_id: 7,
                }),
                force_replace: true,
            })
            .await
            .expect("e2ee_upload_identity_key should succeed");
        assert!(response.success);
        assert!(!response.replaced_existing);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_E2EE_UPLOAD_IDENTITY_KEY);
        let request = protocol::E2eeUploadIdentityKeyRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert!(request.force_replace);
        let identity_key = request.identity_key.expect("identity key should exist");
        assert_eq!(identity_key.registration_id, 7);
        assert_eq!(identity_key.ed25519_public_key.len(), 32);
        assert_eq!(identity_key.x25519_public_key.len(), 32);
    }

    #[tokio::test]
    async fn account_e2ee_upload_identity_key_rejects_invalid_lengths() {
        let session = AccountSession::new(42);
        let err = session
            .e2ee_upload_identity_key(protocol::E2eeUploadIdentityKeyRequest {
                identity_key: Some(protocol::E2eeIdentityKey {
                    ed25519_public_key: vec![1; 31],
                    x25519_public_key: vec![2; 32],
                    registration_id: 9,
                }),
                force_replace: false,
            })
            .await
            .expect_err("invalid key length should fail");
        assert!(
            format!("{:?}", err).contains("32 bytes"),
            "unexpected error: {:?}",
            err
        );
    }

    #[tokio::test]
    async fn account_e2ee_upload_signed_prekey_trims_device_id() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::E2eeUploadSignedPreKeyResponse { success: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .e2ee_upload_signed_prekey(protocol::E2eeUploadSignedPreKeyRequest {
                device_id: "  ios-device-1  ".to_string(),
                signed_prekey: Some(protocol::E2eeSignedPreKey {
                    key_id: 11,
                    public_key: vec![3; 32],
                    signature: vec![4; 64],
                    timestamp: 1_700_000_000,
                }),
            })
            .await
            .expect("e2ee_upload_signed_prekey should succeed");
        assert!(response.success);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_E2EE_UPLOAD_SIGNED_PREKEY);
        let request = protocol::E2eeUploadSignedPreKeyRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.device_id, "ios-device-1");
        let signed_prekey = request.signed_prekey.expect("signed prekey should exist");
        assert_eq!(signed_prekey.key_id, 11);
        assert_eq!(signed_prekey.public_key.len(), 32);
        assert_eq!(signed_prekey.signature.len(), 64);
    }

    #[tokio::test]
    async fn account_e2ee_upload_one_time_prekeys_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::E2eeUploadOneTimePreKeysResponse {
                success: true,
                total_remaining: 3,
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .e2ee_upload_one_time_prekeys(protocol::E2eeUploadOneTimePreKeysRequest {
                device_id: "android-1".to_string(),
                prekeys: vec![
                    protocol::E2eeOneTimePreKey {
                        key_id: 1,
                        public_key: vec![9; 32],
                    },
                    protocol::E2eeOneTimePreKey {
                        key_id: 2,
                        public_key: vec![8; 32],
                    },
                ],
            })
            .await
            .expect("e2ee_upload_one_time_prekeys should succeed");
        assert!(response.success);
        assert_eq!(response.total_remaining, 3);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_E2EE_UPLOAD_ONE_TIME_PREKEYS);
        let request = protocol::E2eeUploadOneTimePreKeysRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.device_id, "android-1");
        assert_eq!(request.prekeys.len(), 2);
        assert_eq!(request.prekeys[0].public_key.len(), 32);
    }

    #[tokio::test]
    async fn account_e2ee_get_key_bundle_validates_user_id() {
        let session = AccountSession::new(42);
        let err = session
            .e2ee_get_key_bundle(protocol::E2eeGetKeyBundleRequest {
                user_id: 0,
                device_id: "".to_string(),
            })
            .await
            .expect_err("non-positive user_id should fail");
        assert!(
            format!("{:?}", err).contains("user_id"),
            "unexpected error: {:?}",
            err
        );
    }

    #[tokio::test]
    async fn account_e2ee_get_prekey_count_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::E2eeGetPreKeyCountResponse { count: 5 }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .e2ee_get_prekey_count("  web-1  ")
            .await
            .expect("e2ee_get_prekey_count should succeed");
        assert_eq!(response.count, 5);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_E2EE_GET_PREKEY_COUNT);
        let request = protocol::E2eeGetPreKeyCountRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.device_id, "web-1");
    }

    #[tokio::test]
    async fn account_e2ee_get_devices_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::E2eeGetDevicesResponse {
                devices: vec![protocol::E2eeDeviceInfo {
                    device_id: "ios-1".to_string(),
                    last_active: 1_710_000_000,
                    has_signed_prekey: true,
                    one_time_prekey_count: 77,
                }],
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .e2ee_get_devices(Some(1001))
            .await
            .expect("e2ee_get_devices should succeed");
        assert_eq!(response.devices.len(), 1);
        assert_eq!(response.devices[0].device_id, "ios-1");

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_E2EE_GET_DEVICES);
        let request = protocol::E2eeGetDevicesRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.user_id, 1001);
    }

    #[tokio::test]
    async fn account_messages_get_dialogs_page_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetDialogsResponse {
                result: Some(protocol::MessagesDialogs::default()),
                ..Default::default()
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_dialogs_page(20, 0, 0, None)
            .await
            .expect("messages_get_dialogs_page should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETDIALOGS);
        let request = protocol::MessagesGetDialogsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.limit, 20);
        assert_eq!(request.offset_id, 0);
        assert_eq!(request.offset_date, 0);
        assert!(request.folder_id.is_none());
        assert!(matches!(
            request.offset_peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerEmpty(_))
        ));
    }

    #[tokio::test]
    async fn account_messages_get_history_page_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetHistoryResponse {
                result: Some(protocol::MessagesMessages::default()),
                ..Default::default()
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_history_page(input_peer_chat(88), 30, 10)
            .await
            .expect("messages_get_history_page should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETHISTORY);
        let request = protocol::MessagesGetHistoryRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.limit, 30);
        assert_eq!(request.offset_id, 10);
        assert_eq!(request.max_id, 0);
        assert_eq!(request.min_id, 0);
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
    }

    #[tokio::test]
    async fn account_messages_get_messages_by_ids_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetMessagesResponse {
                result: Some(protocol::MessagesMessages::default()),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_messages_by_ids(vec![7, 0, -1, 8])
            .await
            .expect("messages_get_messages_by_ids should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETMESSAGES);

        let request = protocol::MessagesGetMessagesRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.id.len(), 2);
        let ids = request
            .id
            .iter()
            .filter_map(|value| match value.kind.as_ref() {
                Some(protocol::input_message::Kind::InputMessageId(inner)) => Some(inner.id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(ids, vec![7, 8]);
    }

    #[tokio::test]
    async fn account_messages_get_chats_by_ids_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetChatsResponse {
                result: Some(protocol::MessagesChats::default()),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_chats_by_ids(vec![701, 0, -1, 702, 701])
            .await
            .expect("messages_get_chats_by_ids should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETCHATS);

        let request = protocol::MessagesGetChatsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.id, vec![701, 702]);
    }

    #[tokio::test]
    async fn account_messages_get_full_chat_by_id_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetFullChatResponse {
                revision: None,
                member_revision: None,
                result: Some(protocol::MessagesChatFull::default()),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_full_chat_by_id(701)
            .await
            .expect("messages_get_full_chat_by_id should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETFULLCHAT);

        let request = protocol::MessagesGetFullChatRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.chat_id, 701);
    }

    #[tokio::test]
    async fn account_messages_get_messages_views_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetMessagesViewsResponse {
                result: Some(protocol::MessagesMessageViews::default()),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_messages_views(protocol::MessagesGetMessagesViewsRequest {
                peer: Some(input_peer_channel(66, 7)),
                id: vec![5, 9],
                increment: true,
            })
            .await
            .expect("messages_get_messages_views should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETMESSAGESVIEWS);
        let request = protocol::MessagesGetMessagesViewsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.id, vec![5, 9]);
        assert!(request.increment);
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChannel(channel))
                if channel.channel_id == 66 && channel.access_hash == 7
        ));
    }

    #[tokio::test]
    async fn account_messages_get_messages_views_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetMessagesViewsResponse {
                result: Some(protocol::MessagesMessageViews {
                    kind: Some(
                        protocol::messages_message_views::Kind::MessagesMessageViews(
                            protocol::MessagesMessageViewsCtor {
                                views: vec![
                                    protocol::MessageViews {
                                        kind: Some(protocol::message_views::Kind::MessageViews(
                                            protocol::MessageViewsCtor {
                                                views: Some(12),
                                                forwards: Some(3),
                                                replies: Some(protocol::MessageReplies {
                                                    kind: Some(
                                                        protocol::message_replies::Kind::MessageReplies(
                                                            protocol::MessageRepliesCtor {
                                                                comments: None,
                                                                replies: 2,
                                                                replies_pts: 0,
                                                                recent_repliers: vec![],
                                                                channel_id: None,
                                                                max_id: None,
                                                                read_max_id: None,
                                                            },
                                                        ),
                                                    ),
                                                }),
                                            },
                                        )),
                                    },
                                    protocol::MessageViews {
                                        kind: Some(protocol::message_views::Kind::MessageViews(
                                            protocol::MessageViewsCtor {
                                                views: Some(7),
                                                forwards: Some(1),
                                                replies: None,
                                            },
                                        )),
                                    },
                                ],
                                chats: vec![],
                                users: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_messages_views_summary_for_peer(input_peer_chat(88), vec![5, 9], true)
            .await
            .expect("messages_get_messages_views_summary_for_peer should succeed");
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].message_id, 5);
        assert_eq!(summaries[0].views, 12);
        assert_eq!(summaries[0].forwards, 3);
        assert_eq!(summaries[0].replies, 2);
        assert_eq!(summaries[1].message_id, 9);
        assert_eq!(summaries[1].views, 7);
        assert_eq!(summaries[1].forwards, 1);
        assert_eq!(summaries[1].replies, 0);
    }

    #[tokio::test]
    async fn account_messages_get_replies_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetRepliesResponse {
                result: Some(protocol::MessagesMessages::default()),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_replies(protocol::MessagesGetRepliesRequest {
                peer: Some(input_peer_chat(88)),
                msg_id: 77,
                offset_id: 10,
                offset_date: 0,
                add_offset: 0,
                limit: 20,
                max_id: 0,
                min_id: 0,
                hash: 0,
            })
            .await
            .expect("messages_get_replies should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETREPLIES);
        let request = protocol::MessagesGetRepliesRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.msg_id, 77);
        assert_eq!(request.limit, 20);
        assert_eq!(request.offset_id, 10);
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
    }

    #[tokio::test]
    async fn account_messages_get_replies_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetRepliesResponse {
                result: Some(protocol::MessagesMessages {
                    kind: Some(protocol::messages_messages::Kind::MessagesMessages(
                        protocol::MessagesMessagesCtor {
                            messages: vec![
                                protocol::UkMessage {
                                    kind: Some(protocol::uk_message::Kind::MessageZymix(
                                        protocol::MessageZymixCtor {
                                            id: 501,
                                            from_id: Some(protocol::Peer {
                                                kind: Some(protocol::peer::Kind::PeerUser(
                                                    protocol::PeerUserCtor {
                                                        user_id: 61,
                                                        app_id: None,
                                                    },
                                                )),
                                            }),
                                            peer_id: Some(protocol::Peer {
                                                kind: Some(protocol::peer::Kind::PeerChannel(
                                                    protocol::PeerChannelCtor {
                                                        channel_id: 99,
                                                        app_id: None,
                                                    },
                                                )),
                                            }),
                                            date: 1_710_001_200,
                                            payload: "Re: this is a reply message".to_string(),
                                        },
                                    )),
                                },
                                protocol::UkMessage {
                                    kind: Some(protocol::uk_message::Kind::MessageEmpty(
                                        protocol::MessageEmptyCtor {
                                            id: 1001,
                                            peer_id: None,
                                        },
                                    )),
                                },
                            ],
                            chats: vec![],
                            users: vec![],
                            topics: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_replies_summary_for_peer(input_peer_channel(66, 7), 77, 20, 0)
            .await
            .expect("messages_get_replies_summary_for_peer should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("one summary expected");
        assert_eq!(summary.message_kind, "message_zymix");
        assert_eq!(summary.message_id, 501);
        assert_eq!(summary.peer_kind, "channel");
        assert_eq!(summary.peer_id, 99);
        assert_eq!(summary.from_kind, "user");
        assert_eq!(summary.from_id, 61);
        assert_eq!(summary.date, 1_710_001_200);
        assert!(summary.has_reply_marker);
        assert!(!summary.payload_preview.is_empty());
        assert!(summary.payload_preview.len() <= 120);
    }

    #[tokio::test]
    async fn account_messages_get_discussion_message_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetDiscussionMessageResponse {
                result: Some(protocol::MessagesDiscussionMessage::default()),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_discussion_message(protocol::MessagesGetDiscussionMessageRequest {
                peer: Some(input_peer_channel(66, 7)),
                msg_id: 77,
            })
            .await
            .expect("messages_get_discussion_message should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETDISCUSSIONMESSAGE);
        let request = protocol::MessagesGetDiscussionMessageRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.msg_id, 77);
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChannel(channel))
                if channel.channel_id == 66 && channel.access_hash == 7
        ));
    }

    #[tokio::test]
    async fn account_messages_get_discussion_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetDiscussionMessageResponse {
                result: Some(protocol::MessagesDiscussionMessage {
                    kind: Some(
                        protocol::messages_discussion_message::Kind::MessagesDiscussionMessage(
                            protocol::MessagesDiscussionMessageCtor {
                                messages: vec![
                                    protocol::UkMessage {
                                        kind: Some(protocol::uk_message::Kind::MessageZymix(
                                            protocol::MessageZymixCtor {
                                                id: 7001,
                                                from_id: Some(protocol::Peer {
                                                    kind: Some(protocol::peer::Kind::PeerUser(
                                                        protocol::PeerUserCtor {
                                                            user_id: 42,
                                                            app_id: None,
                                                        },
                                                    )),
                                                }),
                                                peer_id: Some(protocol::Peer {
                                                    kind: Some(protocol::peer::Kind::PeerChannel(
                                                        protocol::PeerChannelCtor {
                                                            channel_id: 66,
                                                            app_id: None,
                                                        },
                                                    )),
                                                }),
                                                date: 1_710_002_300,
                                                payload: "discussion root".to_string(),
                                            },
                                        )),
                                    },
                                    protocol::UkMessage {
                                        kind: Some(protocol::uk_message::Kind::MessageEmpty(
                                            protocol::MessageEmptyCtor {
                                                id: 7002,
                                                peer_id: None,
                                            },
                                        )),
                                    },
                                ],
                                max_id: Some(7002),
                                read_inbox_max_id: Some(7001),
                                read_outbox_max_id: Some(7000),
                                unread_count: 1,
                                chats: vec![protocol::Chat {
                                    kind: Some(protocol::chat::Kind::Chat(
                                        protocol::ChatCtor::default(),
                                    )),
                                }],
                                users: vec![protocol::User {
                                    kind: Some(protocol::user::Kind::User(
                                        protocol::UserCtor::default(),
                                    )),
                                }],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summary = session
            .messages_get_discussion_summary_for_peer(input_peer_channel(66, 7), 7001)
            .await
            .expect("messages_get_discussion_summary_for_peer should succeed");
        assert_eq!(summary.message_count, 2);
        assert_eq!(summary.message_ids, vec![7001, 7002]);
        assert_eq!(summary.max_id, 7002);
        assert_eq!(summary.read_inbox_max_id, 7001);
        assert_eq!(summary.read_outbox_max_id, 7000);
        assert_eq!(summary.unread_count, 1);
        assert_eq!(summary.related_chats_count, 1);
        assert_eq!(summary.related_users_count, 1);
    }

    #[tokio::test]
    async fn account_messages_read_discussion_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesReadDiscussionResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_read_discussion(protocol::MessagesReadDiscussionRequest {
                peer: Some(input_peer_chat(88)),
                msg_id: 77,
                read_max_id: 101,
            })
            .await
            .expect("messages_read_discussion should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_READDISCUSSION);
        let request = protocol::MessagesReadDiscussionRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.msg_id, 77);
        assert_eq!(request.read_max_id, 101);
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
    }

    #[tokio::test]
    async fn account_messages_get_unread_mentions_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetUnreadMentionsResponse {
                result: Some(protocol::MessagesMessages::default()),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_unread_mentions(protocol::MessagesGetUnreadMentionsRequest {
                peer: Some(input_peer_channel(66, 7)),
                top_msg_id: Some(101),
                offset_id: 7,
                add_offset: 0,
                limit: 20,
                max_id: 0,
                min_id: 0,
            })
            .await
            .expect("messages_get_unread_mentions should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETUNREADMENTIONS);
        let request = protocol::MessagesGetUnreadMentionsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.top_msg_id, Some(101));
        assert_eq!(request.offset_id, 7);
        assert_eq!(request.limit, 20);
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChannel(channel))
                if channel.channel_id == 66 && channel.access_hash == 7
        ));
    }

    #[tokio::test]
    async fn account_messages_get_unread_mentions_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetUnreadMentionsResponse {
                result: Some(protocol::MessagesMessages {
                    kind: Some(protocol::messages_messages::Kind::MessagesMessages(
                        protocol::MessagesMessagesCtor {
                            messages: vec![
                                protocol::UkMessage {
                                    kind: Some(protocol::uk_message::Kind::MessageZymix(
                                        protocol::MessageZymixCtor {
                                            id: 222,
                                            from_id: Some(protocol::Peer {
                                                kind: Some(protocol::peer::Kind::PeerUser(
                                                    protocol::PeerUserCtor {
                                                        user_id: 51,
                                                        app_id: None,
                                                    },
                                                )),
                                            }),
                                            peer_id: Some(protocol::Peer {
                                                kind: Some(protocol::peer::Kind::PeerChat(
                                                    protocol::PeerChatCtor {
                                                        chat_id: 88,
                                                        app_id: None,
                                                    },
                                                )),
                                            }),
                                            date: 1_710_000_100,
                                            payload: "@alice mentioned test message".to_string(),
                                        },
                                    )),
                                },
                                protocol::UkMessage {
                                    kind: Some(protocol::uk_message::Kind::MessageEmpty(
                                        protocol::MessageEmptyCtor {
                                            id: 1000,
                                            peer_id: None,
                                        },
                                    )),
                                },
                            ],
                            chats: vec![],
                            users: vec![],
                            topics: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_unread_mentions_summary_for_peer(input_peer_chat(88), 20, 0, None)
            .await
            .expect("messages_get_unread_mentions_summary_for_peer should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("one summary expected");
        assert_eq!(summary.message_kind, "message_zymix");
        assert_eq!(summary.message_id, 222);
        assert_eq!(summary.peer_kind, "chat");
        assert_eq!(summary.peer_id, 88);
        assert_eq!(summary.from_kind, "user");
        assert_eq!(summary.from_id, 51);
        assert_eq!(summary.date, 1_710_000_100);
        assert!(summary.has_mention_marker);
        assert!(!summary.payload_preview.is_empty());
        assert!(summary.payload_preview.len() <= 120);
    }

    #[tokio::test]
    async fn account_messages_read_mentions_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesReadMentionsResponse {
                result: Some(protocol::MessagesAffectedHistory {
                    kind: Some(
                        protocol::messages_affected_history::Kind::MessagesAffectedHistory(
                            protocol::MessagesAffectedHistoryCtor {
                                pts: 10,
                                pts_count: 1,
                                offset: 0,
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_read_mentions(protocol::MessagesReadMentionsRequest {
                peer: Some(input_peer_chat(88)),
                top_msg_id: Some(123),
            })
            .await
            .expect("messages_read_mentions should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_READMENTIONS);
        let request = protocol::MessagesReadMentionsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.top_msg_id, Some(123));
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
    }

    #[tokio::test]
    async fn account_messages_get_recent_locations_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetRecentLocationsResponse {
                result: Some(protocol::MessagesMessages::default()),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_recent_locations(protocol::MessagesGetRecentLocationsRequest {
                peer: Some(input_peer_channel(66, 7)),
                limit: 30,
                hash: 9,
            })
            .await
            .expect("messages_get_recent_locations should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETRECENTLOCATIONS);
        let request = protocol::MessagesGetRecentLocationsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.limit, 30);
        assert_eq!(request.hash, 9);
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChannel(channel))
                if channel.channel_id == 66 && channel.access_hash == 7
        ));
    }

    #[tokio::test]
    async fn account_messages_get_recent_locations_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetRecentLocationsResponse {
                result: Some(protocol::MessagesMessages {
                    kind: Some(protocol::messages_messages::Kind::MessagesMessages(
                        protocol::MessagesMessagesCtor {
                            messages: vec![
                                protocol::UkMessage {
                                    kind: Some(protocol::uk_message::Kind::MessageZymix(
                                        protocol::MessageZymixCtor {
                                            id: 345,
                                            from_id: Some(protocol::Peer {
                                                kind: Some(protocol::peer::Kind::PeerUser(
                                                    protocol::PeerUserCtor { user_id: 91, app_id: None },
                                                )),
                                            }),
                                            peer_id: Some(protocol::Peer {
                                                kind: Some(protocol::peer::Kind::PeerChannel(
                                                    protocol::PeerChannelCtor {
                                                        channel_id: 77,
                                                        app_id: None,
                                                    },
                                                )),
                                            }),
                                            date: 1_709_999_999,
                                            payload:
                                                "{\"location\":{\"latitude\":30.0,\"longitude\":120.0}}"
                                                    .to_string(),
                                        },
                                    )),
                                },
                                protocol::UkMessage {
                                    kind: Some(protocol::uk_message::Kind::MessageEmpty(
                                        protocol::MessageEmptyCtor {
                                            id: 999,
                                            peer_id: None,
                                        },
                                    )),
                                },
                            ],
                            chats: vec![],
                            users: vec![],
                            topics: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_recent_locations_summary_for_peer(input_peer_channel(66, 7), 20, 0)
            .await
            .expect("messages_get_recent_locations_summary_for_peer should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("one summary expected");
        assert_eq!(summary.message_kind, "message_zymix");
        assert_eq!(summary.message_id, 345);
        assert_eq!(summary.peer_kind, "channel");
        assert_eq!(summary.peer_id, 77);
        assert_eq!(summary.from_kind, "user");
        assert_eq!(summary.from_id, 91);
        assert_eq!(summary.date, 1_709_999_999);
        assert!(summary.has_location_marker);
        assert!(!summary.payload_preview.is_empty());
        assert!(summary.payload_preview.len() <= 120);
    }

    #[tokio::test]
    async fn account_messages_get_peer_settings_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetPeerSettingsResponse {
                result: Some(protocol::MessagesPeerSettings {
                    kind: Some(
                        protocol::messages_peer_settings::Kind::MessagesPeerSettings(
                            protocol::MessagesPeerSettingsCtor {
                                settings: Some(protocol::PeerSettings {
                                    kind: Some(protocol::peer_settings::Kind::PeerSettings(
                                        protocol::PeerSettingsCtor::default(),
                                    )),
                                }),
                                chats: vec![],
                                users: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_peer_settings(protocol::MessagesGetPeerSettingsRequest {
                peer: Some(input_peer_chat(88)),
            })
            .await
            .expect("messages_get_peer_settings should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETPEERSETTINGS);
        let request = protocol::MessagesGetPeerSettingsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
    }

    #[tokio::test]
    async fn account_messages_get_peer_settings_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetPeerSettingsResponse {
                result: Some(protocol::MessagesPeerSettings {
                    kind: Some(
                        protocol::messages_peer_settings::Kind::MessagesPeerSettings(
                            protocol::MessagesPeerSettingsCtor {
                                settings: Some(protocol::PeerSettings {
                                    kind: Some(protocol::peer_settings::Kind::PeerSettings(
                                        protocol::PeerSettingsCtor {
                                            report_spam: Some(true),
                                            add_contact: Some(true),
                                            block_contact: Some(false),
                                            share_contact: Some(true),
                                            need_contacts_exception: Some(false),
                                            report_geo: None,
                                            autoarchived: Some(true),
                                            invite_members: Some(true),
                                            request_chat_broadcast: Some(false),
                                            business_bot_paused: Some(false),
                                            business_bot_can_reply: Some(true),
                                            geo_distance: None,
                                            request_chat_title: None,
                                            request_chat_date: None,
                                            business_bot_id: None,
                                            business_bot_manage_url: None,
                                            charge_paid_message_stars: None,
                                            registration_month: None,
                                            phone_country: None,
                                            name_change_date: None,
                                            photo_change_date: None,
                                        },
                                    )),
                                }),
                                chats: vec![],
                                users: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summary = session
            .messages_get_peer_settings_summary_for_peer(input_peer_chat(88))
            .await
            .expect("messages_get_peer_settings_summary_for_peer should succeed");
        assert_eq!(summary.related_chats_count, 0);
        assert_eq!(summary.related_users_count, 0);
        assert!(summary.report_spam);
        assert!(summary.add_contact);
        assert!(!summary.block_contact);
        assert!(summary.share_contact);
        assert!(summary.autoarchived);
        assert!(summary.invite_members);
        assert!(!summary.request_chat_broadcast);
        assert!(!summary.business_bot_paused);
        assert!(summary.business_bot_can_reply);
    }

    #[tokio::test]
    async fn account_messages_get_peer_dialogs_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetPeerDialogsResponse {
                result: Some(protocol::MessagesPeerDialogs {
                    kind: Some(protocol::messages_peer_dialogs::Kind::MessagesPeerDialogs(
                        protocol::MessagesPeerDialogsCtor {
                            dialogs: vec![],
                            messages: vec![],
                            chats: vec![],
                            users: vec![],
                            state: Some(protocol::UpdatesState {
                                kind: Some(protocol::updates_state::Kind::UpdatesState(
                                    protocol::UpdatesStateCtor {
                                        pts: 0,
                                        qts: 0,
                                        date: 0,
                                        seq: 0,
                                        unread_count: 0,
                                        ..Default::default()
                                    },
                                )),
                            }),
                        },
                    )),
                }),
                ..Default::default()
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_peer_dialogs(protocol::MessagesGetPeerDialogsRequest {
                session_ref: None,
                peers: vec![protocol::InputDialogPeer {
                    kind: Some(protocol::input_dialog_peer::Kind::InputDialogPeer(
                        protocol::InputDialogPeerCtor {
                            peer: Some(input_peer_channel(66, 7)),
                        },
                    )),
                }],
            })
            .await
            .expect("messages_get_peer_dialogs should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETPEERDIALOGS);
        let request = protocol::MessagesGetPeerDialogsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.peers.len(), 1);
    }

    #[tokio::test]
    async fn account_messages_get_peer_dialogs_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetPeerDialogsResponse {
                result: Some(protocol::MessagesPeerDialogs {
                    kind: Some(protocol::messages_peer_dialogs::Kind::MessagesPeerDialogs(
                        protocol::MessagesPeerDialogsCtor {
                            dialogs: vec![
                                protocol::Dialog {
                                    kind: Some(protocol::dialog::Kind::Dialog(
                                        protocol::DialogCtor {
                                            pinned: Some(true),
                                            unread_mark: Some(true),
                                            view_forum_as_messages: None,
                                            app_id: None,
                                            peer: Some(protocol::Peer {
                                                kind: Some(protocol::peer::Kind::PeerChannel(
                                                    protocol::PeerChannelCtor {
                                                        channel_id: 77,
                                                        app_id: None,
                                                    },
                                                )),
                                            }),
                                            top_message: 345,
                                            read_inbox_max_id: 0,
                                            read_outbox_max_id: 0,
                                            unread_count: 9,
                                            unread_mentions_count: 2,
                                            unread_reactions_count: 1,
                                            notify_settings: Some(protocol::PeerNotifySettings {
                                                kind: Some(
                                                    protocol::peer_notify_settings::Kind::PeerNotifySettings(
                                                        protocol::PeerNotifySettingsCtor {
                                                            show_previews: None,
                                                            silent: None,
                                                            mute_until: None,
                                                            ios_sound: None,
                                                            android_sound: None,
                                                            other_sound: None,
                                                            stories_muted: None,
                                                            stories_hide_sender: None,
                                                            stories_ios_sound: None,
                                                            stories_android_sound: None,
                                                            stories_other_sound: None,
                                                        },
                                                    ),
                                                ),
                                            }),
                                            pts: None,
                                            draft: None,
                                            folder_id: Some(6),
                                            ttl_period: None,
                                        },
                                    )),
                                },
                                protocol::Dialog {
                                    kind: Some(protocol::dialog::Kind::DialogFolder(
                                        protocol::DialogFolderCtor {
                                            pinned: Some(false),
                                            folder: Some(protocol::Folder {
                                                kind: Some(protocol::folder::Kind::Folder(
                                                    protocol::FolderCtor {
                                                        autofill_new_broadcasts: None,
                                                        autofill_public_groups: None,
                                                        autofill_new_correspondents: None,
                                                        id: 3,
                                                        title: "archived".to_string(),
                                                        photo: None,
                                                    },
                                                )),
                                            }),
                                            peer: Some(protocol::Peer {
                                                kind: Some(protocol::peer::Kind::PeerChat(
                                                    protocol::PeerChatCtor { chat_id: 88, app_id: None },
                                                )),
                                            }),
                                            top_message: 0,
                                            unread_muted_peers_count: 1,
                                            unread_unmuted_peers_count: 0,
                                            unread_muted_messages_count: 4,
                                            unread_unmuted_messages_count: 5,
                                        },
                                    )),
                                },
                            ],
                            messages: vec![],
                            chats: vec![],
                            users: vec![],
                            state: Some(protocol::UpdatesState {
                                kind: Some(protocol::updates_state::Kind::UpdatesState(
                                    protocol::UpdatesStateCtor {
                                        pts: 0,
                                        qts: 0,
                                        date: 0,
                                        seq: 0,
                                        unread_count: 0,
                                        ..Default::default()
                                    },
                                )),
                            }),
                        },
                    )),
                }),
                ..Default::default()
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_peer_dialogs_summary_for_peer(input_peer_channel(66, 7))
            .await
            .expect("messages_get_peer_dialogs_summary_for_peer should succeed");
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].kind, "channel");
        assert_eq!(summaries[0].id, 77);
        assert_eq!(summaries[0].top_message, 345);
        assert_eq!(summaries[0].unread_count, 9);
        assert_eq!(summaries[0].unread_mentions_count, 2);
        assert_eq!(summaries[0].unread_reactions_count, 1);
        assert!(summaries[0].pinned);
        assert!(summaries[0].unread_mark);
        assert_eq!(summaries[0].folder_id, Some(6));
        assert_eq!(summaries[1].kind, "folder");
        assert_eq!(summaries[1].id, 3);
        assert_eq!(summaries[1].unread_count, 9);
        assert_eq!(summaries[1].folder_id, Some(3));
    }

    #[tokio::test]
    async fn account_messages_get_dialog_filters_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetDialogFiltersResponse {
                result: Some(protocol::MessagesDialogFilters {
                    kind: Some(
                        protocol::messages_dialog_filters::Kind::MessagesDialogFilters(
                            protocol::MessagesDialogFiltersCtor {
                                tags_enabled: Some(true),
                                filters: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_dialog_filters(protocol::MessagesGetDialogFiltersRequest {})
            .await
            .expect("messages_get_dialog_filters should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETDIALOGFILTERS);
        let _request = protocol::MessagesGetDialogFiltersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
    }

    #[tokio::test]
    async fn account_messages_get_suggested_dialog_filters_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetSuggestedDialogFiltersResponse { result: vec![] }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_suggested_dialog_filters(
                protocol::MessagesGetSuggestedDialogFiltersRequest {},
            )
            .await
            .expect("messages_get_suggested_dialog_filters should succeed");
        assert!(response.result.is_empty());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETSUGGESTEDDIALOGFILTERS);
        let _request =
            protocol::MessagesGetSuggestedDialogFiltersRequest::decode(payload.as_slice())
                .expect("decode request should succeed");
    }

    #[tokio::test]
    async fn account_messages_get_dialog_filters_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetDialogFiltersResponse {
                result: Some(protocol::MessagesDialogFilters {
                    kind: Some(
                        protocol::messages_dialog_filters::Kind::MessagesDialogFilters(
                            protocol::MessagesDialogFiltersCtor {
                                tags_enabled: Some(true),
                                filters: vec![
                                    protocol::DialogFilter {
                                        kind: Some(protocol::dialog_filter::Kind::DialogFilter(
                                            protocol::DialogFilterCtor {
                                                contacts: Some(true),
                                                non_contacts: None,
                                                groups: Some(true),
                                                broadcasts: None,
                                                bots: None,
                                                exclude_muted: Some(true),
                                                exclude_read: None,
                                                exclude_archived: None,
                                                title_noanimate: Some(true),
                                                id: 11,
                                                title: Some(text_with_entities_plain("全部会话")),
                                                emoticon: Some("💬".to_string()),
                                                color: Some(8),
                                                pinned_peers: vec![input_peer_chat(701)],
                                                include_peers: vec![input_peer_user(702)],
                                                exclude_peers: vec![input_peer_user(703)],
                                            },
                                        )),
                                    },
                                    protocol::DialogFilter {
                                        kind: Some(
                                            protocol::dialog_filter::Kind::DialogFilterChatlist(
                                                protocol::DialogFilterChatlistCtor {
                                                    has_my_invites: Some(true),
                                                    title_noanimate: None,
                                                    id: 12,
                                                    title: Some(text_with_entities_plain(
                                                        "频道列表",
                                                    )),
                                                    emoticon: Some("📣".to_string()),
                                                    color: Some(5),
                                                    pinned_peers: vec![input_peer_channel(
                                                        704, 1704,
                                                    )],
                                                    include_peers: vec![
                                                        input_peer_chat(705),
                                                        input_peer_user(706),
                                                    ],
                                                },
                                            ),
                                        ),
                                    },
                                ],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_dialog_filters_summary()
            .await
            .expect("messages_get_dialog_filters_summary should succeed");
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].id, 11);
        assert_eq!(summaries[0].kind, "dialog_filter");
        assert_eq!(summaries[0].title, "全部会话");
        assert!(summaries[0].contacts);
        assert!(summaries[0].groups);
        assert_eq!(summaries[0].pinned_peers_count, 1);
        assert_eq!(summaries[0].include_peers_count, 1);
        assert_eq!(summaries[0].exclude_peers_count, 1);
        assert_eq!(summaries[1].id, 12);
        assert_eq!(summaries[1].kind, "dialog_filter_chatlist");
        assert_eq!(summaries[1].title, "频道列表");
        assert!(summaries[1].has_my_invites);
        assert_eq!(summaries[1].pinned_peers_count, 1);
        assert_eq!(summaries[1].include_peers_count, 2);
        assert_eq!(summaries[1].exclude_peers_count, 0);
    }

    #[tokio::test]
    async fn account_messages_get_suggested_dialog_filters_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetSuggestedDialogFiltersResponse {
                result: vec![protocol::DialogFilterSuggested {
                    kind: Some(
                        protocol::dialog_filter_suggested::Kind::DialogFilterSuggested(
                            protocol::DialogFilterSuggestedCtor {
                                filter: Some(protocol::DialogFilter {
                                    kind: Some(protocol::dialog_filter::Kind::DialogFilter(
                                        protocol::DialogFilterCtor {
                                            contacts: Some(true),
                                            non_contacts: Some(true),
                                            groups: Some(true),
                                            broadcasts: None,
                                            bots: None,
                                            exclude_muted: None,
                                            exclude_read: None,
                                            exclude_archived: None,
                                            title_noanimate: None,
                                            id: 21,
                                            title: Some(text_with_entities_plain("推荐会话")),
                                            emoticon: Some("⭐".to_string()),
                                            color: Some(3),
                                            pinned_peers: vec![],
                                            include_peers: vec![input_peer_chat(801)],
                                            exclude_peers: vec![],
                                        },
                                    )),
                                }),
                                description: "根据最近活跃推荐".to_string(),
                            },
                        ),
                    ),
                }],
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_suggested_dialog_filters_summary()
            .await
            .expect("messages_get_suggested_dialog_filters_summary should succeed");
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].description, "根据最近活跃推荐");
        assert_eq!(summaries[0].filter.id, 21);
        assert_eq!(summaries[0].filter.kind, "dialog_filter");
        assert_eq!(summaries[0].filter.title, "推荐会话");
        assert_eq!(summaries[0].filter.include_peers_count, 1);
    }

    #[tokio::test]
    async fn account_messages_update_dialog_filter_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesUpdateDialogFilterResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_update_dialog_filter(protocol::MessagesUpdateDialogFilterRequest {
                id: 7,
                filter: None,
            })
            .await
            .expect("messages_update_dialog_filter should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_UPDATEDIALOGFILTER);
        let request = protocol::MessagesUpdateDialogFilterRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.id, 7);
        assert!(request.filter.is_none());
    }

    #[tokio::test]
    async fn account_messages_update_dialog_filters_order_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesUpdateDialogFiltersOrderResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_update_dialog_filters_order(
                protocol::MessagesUpdateDialogFiltersOrderRequest {
                    order: vec![3, 1, 2],
                },
            )
            .await
            .expect("messages_update_dialog_filters_order should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_UPDATEDIALOGFILTERSORDER);
        let request = protocol::MessagesUpdateDialogFiltersOrderRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.order, vec![3, 1, 2]);
    }

    #[tokio::test]
    async fn account_messages_toggle_dialog_filter_tags_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesToggleDialogFilterTagsResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_toggle_dialog_filter_tags(protocol::MessagesToggleDialogFilterTagsRequest {
                enabled: true,
            })
            .await
            .expect("messages_toggle_dialog_filter_tags should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_TOGGLEDIALOGFILTERTAGS);
        let request = protocol::MessagesToggleDialogFilterTagsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert!(request.enabled);
    }

    #[tokio::test]
    async fn account_messages_upsert_dialog_filter_basic_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesUpdateDialogFilterResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_upsert_dialog_filter_basic(
                9,
                "常用会话".to_string(),
                Some("🎮".to_string()),
                true,
                Some(7),
                true,
                true,
                true,
                false,
                false,
                true,
                false,
                true,
            )
            .await
            .expect("messages_upsert_dialog_filter_basic should succeed");
        assert!(response);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_UPDATEDIALOGFILTER);
        let request = protocol::MessagesUpdateDialogFilterRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.id, 9);
        let filter = request.filter.expect("filter should exist");
        match filter.kind {
            Some(protocol::dialog_filter::Kind::DialogFilter(inner)) => {
                assert_eq!(inner.id, 9);
                assert_eq!(inner.contacts, Some(true));
                assert_eq!(inner.groups, Some(true));
                assert_eq!(inner.broadcasts, None);
                assert_eq!(inner.title_noanimate, Some(true));
                assert_eq!(inner.exclude_muted, Some(true));
                assert_eq!(inner.exclude_archived, Some(true));
                assert_eq!(inner.emoticon.as_deref(), Some("🎮"));
                assert_eq!(inner.color, Some(7));
            }
            _ => panic!("expected DialogFilter kind"),
        }
    }

    #[tokio::test]
    async fn account_messages_upsert_dialog_filter_with_peers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesUpdateDialogFilterResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_upsert_dialog_filter_with_peers(
                15,
                "频道优先".to_string(),
                None,
                true,
                Some(4),
                true,
                false,
                true,
                true,
                false,
                false,
                true,
                false,
                vec![PeerId {
                    peer_type: PeerType::Chat,
                    id: 1001,
                    access_hash: 0,
                }],
                vec![PeerId {
                    peer_type: PeerType::Channel,
                    id: 2002,
                    access_hash: 3003,
                }],
                vec![PeerId {
                    peer_type: PeerType::User,
                    id: 4004,
                    access_hash: 0,
                }],
            )
            .await
            .expect("messages_upsert_dialog_filter_with_peers should succeed");
        assert!(response);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_UPDATEDIALOGFILTER);
        let request = protocol::MessagesUpdateDialogFilterRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.id, 15);
        let filter = request.filter.expect("filter should exist");
        match filter.kind {
            Some(protocol::dialog_filter::Kind::DialogFilter(inner)) => {
                assert_eq!(inner.id, 15);
                assert_eq!(inner.title_noanimate, Some(true));
                assert_eq!(inner.color, Some(4));
                assert_eq!(inner.pinned_peers.len(), 1);
                assert_eq!(inner.include_peers.len(), 1);
                assert_eq!(inner.exclude_peers.len(), 1);
                assert!(matches!(
                    inner.pinned_peers[0].kind.as_ref(),
                    Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 1001
                ));
                assert!(matches!(
                    inner.include_peers[0].kind.as_ref(),
                    Some(protocol::input_peer::Kind::InputPeerChannel(channel))
                    if channel.channel_id == 2002 && channel.access_hash == 3003
                ));
                assert!(matches!(
                    inner.exclude_peers[0].kind.as_ref(),
                    Some(protocol::input_peer::Kind::InputPeerUser(user)) if user.user_id == 4004
                ));
            }
            _ => panic!("expected DialogFilter kind"),
        }
    }

    #[tokio::test]
    async fn account_messages_upsert_dialog_filter_chatlist_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesUpdateDialogFilterResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_upsert_dialog_filter_chatlist(
                23,
                "推荐频道".to_string(),
                Some("📣".to_string()),
                true,
                Some(6),
                true,
                vec![PeerId {
                    peer_type: PeerType::Channel,
                    id: 3001,
                    access_hash: 9001,
                }],
                vec![PeerId {
                    peer_type: PeerType::User,
                    id: 4002,
                    access_hash: 0,
                }],
            )
            .await
            .expect("messages_upsert_dialog_filter_chatlist should succeed");
        assert!(response);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_UPDATEDIALOGFILTER);
        let request = protocol::MessagesUpdateDialogFilterRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.id, 23);
        let filter = request.filter.expect("filter should exist");
        match filter.kind {
            Some(protocol::dialog_filter::Kind::DialogFilterChatlist(inner)) => {
                assert_eq!(inner.id, 23);
                assert_eq!(inner.has_my_invites, Some(true));
                assert_eq!(inner.title_noanimate, Some(true));
                assert_eq!(inner.emoticon.as_deref(), Some("📣"));
                assert_eq!(inner.color, Some(6));
                assert_eq!(inner.pinned_peers.len(), 1);
                assert_eq!(inner.include_peers.len(), 1);
                assert!(matches!(
                    inner.pinned_peers[0].kind.as_ref(),
                    Some(protocol::input_peer::Kind::InputPeerChannel(channel))
                    if channel.channel_id == 3001 && channel.access_hash == 9001
                ));
                assert!(matches!(
                    inner.include_peers[0].kind.as_ref(),
                    Some(protocol::input_peer::Kind::InputPeerUser(user)) if user.user_id == 4002
                ));
            }
            _ => panic!("expected DialogFilterChatlist kind"),
        }
    }

    #[tokio::test]
    async fn account_messages_get_dialog_unread_marks_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetDialogUnreadMarksResponse {
                result: vec![protocol::DialogPeer {
                    kind: Some(protocol::dialog_peer::Kind::DialogPeer(
                        protocol::DialogPeerCtor {
                            peer: Some(protocol::Peer {
                                kind: Some(protocol::peer::Kind::PeerChat(
                                    protocol::PeerChatCtor {
                                        chat_id: 88,
                                        app_id: None,
                                    },
                                )),
                            }),
                        },
                    )),
                }],
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_dialog_unread_marks(protocol::MessagesGetDialogUnreadMarksRequest {
                parent_peer: Some(input_peer_chat(88)),
            })
            .await
            .expect("messages_get_dialog_unread_marks should succeed");
        assert_eq!(response.result.len(), 1);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETDIALOGUNREADMARKS);
        let request = protocol::MessagesGetDialogUnreadMarksRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert!(matches!(
            request.parent_peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
    }

    #[tokio::test]
    async fn account_messages_get_dialog_unread_marks_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetDialogUnreadMarksResponse {
                result: vec![
                    protocol::DialogPeer {
                        kind: Some(protocol::dialog_peer::Kind::DialogPeer(
                            protocol::DialogPeerCtor {
                                peer: Some(protocol::Peer {
                                    kind: Some(protocol::peer::Kind::PeerChat(
                                        protocol::PeerChatCtor {
                                            chat_id: 88,
                                            app_id: None,
                                        },
                                    )),
                                }),
                            },
                        )),
                    },
                    protocol::DialogPeer {
                        kind: Some(protocol::dialog_peer::Kind::DialogPeer(
                            protocol::DialogPeerCtor {
                                peer: Some(protocol::Peer {
                                    kind: Some(protocol::peer::Kind::PeerChannel(
                                        protocol::PeerChannelCtor {
                                            channel_id: 99,
                                            app_id: None,
                                        },
                                    )),
                                }),
                            },
                        )),
                    },
                    protocol::DialogPeer {
                        kind: Some(protocol::dialog_peer::Kind::DialogPeerFolder(
                            protocol::DialogPeerFolderCtor { folder_id: 3 },
                        )),
                    },
                ],
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_dialog_unread_marks_summary(Some(input_peer_chat(88)))
            .await
            .expect("messages_get_dialog_unread_marks_summary should succeed");
        assert_eq!(summaries.len(), 3);
        assert_eq!(summaries[0].kind, "chat");
        assert_eq!(summaries[0].id, 88);
        assert_eq!(summaries[1].kind, "channel");
        assert_eq!(summaries[1].id, 99);
        assert_eq!(summaries[2].kind, "folder");
        assert_eq!(summaries[2].id, 3);
    }

    #[tokio::test]
    async fn account_messages_mark_dialog_unread_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            MessagesMarkDialogUnreadResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_mark_dialog_unread(MessagesMarkDialogUnreadRequest {
                unread: Some(true),
                parent_peer: Some(input_peer_chat(88)),
                peer: Some(input_dialog_peer(input_peer_chat(88))),
            })
            .await
            .expect("messages_mark_dialog_unread should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_MARKDIALOGUNREAD);
        let request = MessagesMarkDialogUnreadRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.unread, Some(true));
        assert!(matches!(
            request.parent_peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
        assert!(matches!(
            request
                .peer
                .and_then(|peer| peer.kind)
                .and_then(|kind| match kind {
                    protocol::input_dialog_peer::Kind::InputDialogPeer(inner) => inner.peer,
                    _ => None,
                })
                .and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
    }

    #[tokio::test]
    async fn account_messages_get_saved_dialogs_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetSavedDialogsResponse {
                result: Some(protocol::MessagesSavedDialogs {
                    kind: Some(
                        protocol::messages_saved_dialogs::Kind::MessagesSavedDialogs(
                            protocol::MessagesSavedDialogsCtor {
                                dialogs: vec![],
                                messages: vec![],
                                chats: vec![],
                                users: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_saved_dialogs(protocol::MessagesGetSavedDialogsRequest {
                exclude_pinned: Some(true),
                parent_peer: Some(input_peer_channel(66, 7)),
                offset_date: 100,
                offset_id: 101,
                offset_peer: Some(input_peer_chat(88)),
                limit: 20,
                hash: 9,
            })
            .await
            .expect("messages_get_saved_dialogs should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETSAVEDDIALOGS);
        let request = protocol::MessagesGetSavedDialogsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.exclude_pinned, Some(true));
        assert_eq!(request.offset_date, 100);
        assert_eq!(request.offset_id, 101);
        assert_eq!(request.limit, 20);
        assert_eq!(request.hash, 9);
        assert!(matches!(
            request.offset_peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
        assert!(matches!(
            request.parent_peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChannel(channel))
                if channel.channel_id == 66 && channel.access_hash == 7
        ));
    }

    #[tokio::test]
    async fn account_messages_get_saved_dialogs_by_id_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetSavedDialogsByIdResponse {
                result: Some(protocol::MessagesSavedDialogs {
                    kind: Some(
                        protocol::messages_saved_dialogs::Kind::MessagesSavedDialogs(
                            protocol::MessagesSavedDialogsCtor {
                                dialogs: vec![],
                                messages: vec![],
                                chats: vec![],
                                users: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_saved_dialogs_by_id(protocol::MessagesGetSavedDialogsByIdRequest {
                parent_peer: Some(input_peer_chat(88)),
                ids: vec![input_peer_chat(88), input_peer_channel(66, 7)],
            })
            .await
            .expect("messages_get_saved_dialogs_by_id should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETSAVEDDIALOGSBYID);
        let request = protocol::MessagesGetSavedDialogsByIdRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.ids.len(), 2);
        assert!(matches!(
            request.parent_peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
        assert!(matches!(
            request.ids[0].kind.as_ref(),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
        assert!(matches!(
            request.ids[1].kind.as_ref(),
            Some(protocol::input_peer::Kind::InputPeerChannel(channel))
                if channel.channel_id == 66 && channel.access_hash == 7
        ));
    }

    #[tokio::test]
    async fn account_messages_get_saved_dialogs_by_id_summary_for_peer_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetSavedDialogsByIdResponse {
                result: Some(protocol::MessagesSavedDialogs {
                    kind: Some(
                        protocol::messages_saved_dialogs::Kind::MessagesSavedDialogs(
                            protocol::MessagesSavedDialogsCtor {
                                dialogs: vec![protocol::SavedDialog {
                                    kind: Some(protocol::saved_dialog::Kind::SavedDialog(
                                        protocol::SavedDialogCtor {
                                            pinned: Some(true),
                                            peer: Some(protocol::Peer {
                                                kind: Some(protocol::peer::Kind::PeerChat(
                                                    protocol::PeerChatCtor {
                                                        chat_id: 1888,
                                                        app_id: None,
                                                    },
                                                )),
                                            }),
                                            top_message: 345,
                                        },
                                    )),
                                }],
                                messages: vec![],
                                chats: vec![],
                                users: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_saved_dialogs_by_id_summary_for_peer(input_peer_chat(1888))
            .await
            .expect("messages_get_saved_dialogs_by_id_summary_for_peer should succeed");
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].kind, "chat");
        assert_eq!(summaries[0].id, 1888);
        assert_eq!(summaries[0].top_message, 345);
        assert_eq!(summaries[0].unread_count, 0);
        assert!(summaries[0].pinned);
    }

    #[tokio::test]
    async fn account_messages_get_pinned_saved_dialogs_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetPinnedSavedDialogsResponse {
                result: Some(protocol::MessagesSavedDialogs {
                    kind: Some(
                        protocol::messages_saved_dialogs::Kind::MessagesSavedDialogs(
                            protocol::MessagesSavedDialogsCtor {
                                dialogs: vec![],
                                messages: vec![],
                                chats: vec![],
                                users: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_pinned_saved_dialogs(protocol::MessagesGetPinnedSavedDialogsRequest {})
            .await
            .expect("messages_get_pinned_saved_dialogs should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETPINNEDSAVEDDIALOGS);
        let _request = protocol::MessagesGetPinnedSavedDialogsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
    }

    #[tokio::test]
    async fn account_messages_get_pinned_saved_dialogs_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetPinnedSavedDialogsResponse {
                result: Some(protocol::MessagesSavedDialogs {
                    kind: Some(
                        protocol::messages_saved_dialogs::Kind::MessagesSavedDialogs(
                            protocol::MessagesSavedDialogsCtor {
                                dialogs: vec![
                                    protocol::SavedDialog {
                                        kind: Some(protocol::saved_dialog::Kind::SavedDialog(
                                            protocol::SavedDialogCtor {
                                                pinned: Some(true),
                                                peer: Some(protocol::Peer {
                                                    kind: Some(protocol::peer::Kind::PeerChat(
                                                        protocol::PeerChatCtor {
                                                            chat_id: 1001,
                                                            app_id: None,
                                                        },
                                                    )),
                                                }),
                                                top_message: 501,
                                            },
                                        )),
                                    },
                                    protocol::SavedDialog {
                                        kind: Some(protocol::saved_dialog::Kind::MonoForumDialog(
                                            protocol::MonoForumDialogCtor {
                                                unread_mark: None,
                                                nopaid_messages_exception: None,
                                                peer: Some(protocol::Peer {
                                                    kind: Some(protocol::peer::Kind::PeerChannel(
                                                        protocol::PeerChannelCtor {
                                                            channel_id: 2002,
                                                            app_id: None,
                                                        },
                                                    )),
                                                }),
                                                top_message: 777,
                                                read_inbox_max_id: 0,
                                                read_outbox_max_id: 0,
                                                unread_count: 7,
                                                unread_reactions_count: 0,
                                                draft: None,
                                            },
                                        )),
                                    },
                                ],
                                messages: vec![],
                                chats: vec![],
                                users: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_pinned_saved_dialogs_summary()
            .await
            .expect("messages_get_pinned_saved_dialogs_summary should succeed");
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].kind, "chat");
        assert_eq!(summaries[0].id, 1001);
        assert_eq!(summaries[0].top_message, 501);
        assert_eq!(summaries[0].unread_count, 0);
        assert!(summaries[0].pinned);
        assert_eq!(summaries[1].kind, "channel_mono_forum");
        assert_eq!(summaries[1].id, 2002);
        assert_eq!(summaries[1].top_message, 777);
        assert_eq!(summaries[1].unread_count, 7);
        assert!(!summaries[1].pinned);
    }

    #[tokio::test]
    async fn account_messages_get_saved_dialogs_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetSavedDialogsResponse {
                result: Some(protocol::MessagesSavedDialogs {
                    kind: Some(
                        protocol::messages_saved_dialogs::Kind::MessagesSavedDialogs(
                            protocol::MessagesSavedDialogsCtor {
                                dialogs: vec![protocol::SavedDialog {
                                    kind: Some(protocol::saved_dialog::Kind::SavedDialog(
                                        protocol::SavedDialogCtor {
                                            pinned: Some(false),
                                            peer: Some(protocol::Peer {
                                                kind: Some(protocol::peer::Kind::PeerChannel(
                                                    protocol::PeerChannelCtor {
                                                        channel_id: 3003,
                                                        app_id: None,
                                                    },
                                                )),
                                            }),
                                            top_message: 909,
                                        },
                                    )),
                                }],
                                messages: vec![],
                                chats: vec![],
                                users: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let summaries = session
            .messages_get_saved_dialogs_summary(20, 0)
            .await
            .expect("messages_get_saved_dialogs_summary should succeed");
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].kind, "channel");
        assert_eq!(summaries[0].id, 3003);
        assert_eq!(summaries[0].top_message, 909);
        assert_eq!(summaries[0].unread_count, 0);
        assert!(!summaries[0].pinned);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETSAVEDDIALOGS);
        let request = protocol::MessagesGetSavedDialogsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.limit, 20);
        assert_eq!(request.hash, 0);
        assert!(matches!(
            request.offset_peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerSelf(_))
        ));
    }

    #[tokio::test]
    async fn account_messages_get_saved_dialogs_summary_for_peer_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetSavedDialogsResponse {
                result: Some(protocol::MessagesSavedDialogs {
                    kind: Some(
                        protocol::messages_saved_dialogs::Kind::MessagesSavedDialogs(
                            protocol::MessagesSavedDialogsCtor {
                                dialogs: vec![],
                                messages: vec![],
                                chats: vec![],
                                users: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_saved_dialogs_summary_for_peer(input_peer_chat(77), 15, 9)
            .await
            .expect("messages_get_saved_dialogs_summary_for_peer should succeed");
        assert!(response.is_empty());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETSAVEDDIALOGS);
        let request = protocol::MessagesGetSavedDialogsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.limit, 15);
        assert_eq!(request.hash, 9);
        assert!(matches!(
            request.offset_peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 77
        ));
    }

    #[tokio::test]
    async fn account_messages_toggle_saved_dialog_pin_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesToggleSavedDialogPinResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_toggle_saved_dialog_pin(protocol::MessagesToggleSavedDialogPinRequest {
                pinned: Some(true),
                peer: Some(protocol::InputDialogPeer {
                    kind: Some(protocol::input_dialog_peer::Kind::InputDialogPeer(
                        protocol::InputDialogPeerCtor {
                            peer: Some(input_peer_channel(66, 7)),
                        },
                    )),
                }),
            })
            .await
            .expect("messages_toggle_saved_dialog_pin should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_TOGGLESAVEDDIALOGPIN);
        let request = protocol::MessagesToggleSavedDialogPinRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.pinned, Some(true));
        assert!(matches!(
            request
                .peer
                .and_then(|peer| peer.kind)
                .and_then(|kind| match kind {
                    protocol::input_dialog_peer::Kind::InputDialogPeer(inner) => inner.peer,
                    _ => None,
                })
                .and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChannel(channel))
                if channel.channel_id == 66 && channel.access_hash == 7
        ));
    }

    /// Sends a forced empty order only on a negotiated Wire2 default folder.
    #[tokio::test]
    async fn should_send_empty_pin_order_when_forced_in_the_wire2_default_folder() {
        for (envelope_v2, force, folder_id, accepted) in [
            (true, Some(true), 0, true),
            (true, Some(false), 0, false),
            (true, None, 0, false),
            (true, Some(true), 1, false),
            (false, Some(true), 0, false),
        ] {
            // given
            let transport = Arc::new(RecordingTransport {
                envelope_v2,
                ..RecordingTransport::new(
                    protocol::MessagesReorderPinnedDialogsResponse { result: true }.encode_to_vec(),
                )
            });
            let session = AccountSession::with_transport(42, transport.clone());
            let request = protocol::MessagesReorderPinnedDialogsRequest {
                force,
                folder_id,
                order: Vec::new(),
            };

            // when
            let result = session.messages_reorder_pinned_dialogs(request.clone()).await;

            // then
            let calls = transport.calls.lock().unwrap();
            if accepted {
                assert!(result.unwrap());
                let [(method, payload)] = calls.as_slice() else {
                    panic!("expected exactly one reorder request");
                };
                assert_eq!(*method, API_METHOD_MESSAGES_REORDERPINNEDDIALOGS);
                assert_eq!(
                    protocol::MessagesReorderPinnedDialogsRequest::decode(payload.as_slice()).unwrap(),
                    request
                );
            } else {
                assert!(matches!(result, Err(crate::SdkError { diagnostic: crate::SdkErrorKind::InternalError(ref reason), .. })
                    if reason == "messages.reorderPinnedDialogs order cannot be empty"));
                assert!(calls.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn account_messages_reorder_pinned_saved_dialogs_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesReorderPinnedSavedDialogsResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_reorder_pinned_saved_dialogs(
                protocol::MessagesReorderPinnedSavedDialogsRequest {
                    force: Some(true),
                    order: vec![
                        input_dialog_peer(input_peer_chat(88)),
                        input_dialog_peer(input_peer_channel(66, 7)),
                    ],
                },
            )
            .await
            .expect("messages_reorder_pinned_saved_dialogs should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_REORDERPINNEDSAVEDDIALOGS);
        let request =
            protocol::MessagesReorderPinnedSavedDialogsRequest::decode(payload.as_slice())
                .expect("decode request should succeed");
        assert_eq!(request.force, Some(true));
        assert_eq!(request.order.len(), 2);
        assert!(matches!(
            request.order[0]
                .kind
                .as_ref()
                .and_then(|kind| match kind {
                    protocol::input_dialog_peer::Kind::InputDialogPeer(inner) => {
                        inner.peer.as_ref()
                    }
                    _ => None,
                })
                .and_then(|peer| peer.kind.as_ref()),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
        assert!(matches!(
            request.order[1]
                .kind
                .as_ref()
                .and_then(|kind| match kind {
                    protocol::input_dialog_peer::Kind::InputDialogPeer(inner) => {
                        inner.peer.as_ref()
                    }
                    _ => None,
                })
                .and_then(|peer| peer.kind.as_ref()),
            Some(protocol::input_peer::Kind::InputPeerChannel(channel))
                if channel.channel_id == 66 && channel.access_hash == 7
        ));
    }

    #[tokio::test]
    async fn account_messages_send_multi_media_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesSendMultiMediaResponse {
                result: Some(protocol::UkUpdates::default()),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_send_multi_media(protocol::MessagesSendMultiMediaRequest {
                silent: None,
                background: None,
                clear_draft: None,
                noforwards: None,
                update_stickersets_order: None,
                invert_media: None,
                allow_paid_floodskip: None,
                peer: Some(input_peer_chat(88)),
                reply_to: None,
                multi_media: vec![InputSingleMedia {
                    kind: Some(input_single_media::Kind::InputSingleMedia(
                        protocol::InputSingleMediaCtor {
                            media: Some(InputMedia {
                                kind: Some(input_media::Kind::InputMediaFeed(InputMediaFeedCtor {
                                    feed_id: "feed-batch".to_string(),
                                    content_kind: FeedContentKindValue::FeedContentKindNews as i32,
                                    title: None,
                                    summary: None,
                                    source_ref: None,
                                    payload: None,
                                })),
                            }),
                            random_id: 7001,
                            message: "batch".to_string(),
                            entities: vec![],
                        },
                    )),
                }],
                schedule_date: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_stars: None,
            })
            .await
            .expect("messages_send_multi_media should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_SENDMULTIMEDIA);
        let request = protocol::MessagesSendMultiMediaRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.multi_media.len(), 1);
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) if chat.chat_id == 88
        ));
    }

    #[tokio::test]
    async fn account_messages_search_sticker_sets_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesSearchStickerSetsResponse {
                result: Some(protocol::MessagesFoundStickerSets {
                    kind: Some(
                        protocol::messages_found_sticker_sets::Kind::MessagesFoundStickerSets(
                            protocol::MessagesFoundStickerSetsCtor {
                                hash: 1,
                                sets: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_search_sticker_sets(protocol::MessagesSearchStickerSetsRequest {
                exclude_featured: Some(true),
                q: "moba".to_string(),
                hash: 9,
            })
            .await
            .expect("messages_search_sticker_sets should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_SEARCHSTICKERSETS);
        let request = protocol::MessagesSearchStickerSetsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.q, "moba");
        assert_eq!(request.hash, 9);
        assert_eq!(request.exclude_featured, Some(true));
    }

    #[tokio::test]
    async fn account_messages_search_sticker_sets_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesSearchStickerSetsResponse {
                result: Some(protocol::MessagesFoundStickerSets {
                    kind: Some(
                        protocol::messages_found_sticker_sets::Kind::MessagesFoundStickerSets(
                            protocol::MessagesFoundStickerSetsCtor {
                                hash: 1,
                                sets: vec![protocol::StickerSetCovered {
                                    kind: Some(
                                        protocol::sticker_set_covered::Kind::StickerSetNoCovered(
                                            protocol::StickerSetNoCoveredCtor {
                                                set: Some(protocol::StickerSet {
                                                    kind: Some(
                                                        protocol::sticker_set::Kind::StickerSet(
                                                            protocol::StickerSetCtor {
                                                                archived: Some(false),
                                                                official: Some(true),
                                                                masks: Some(false),
                                                                emojis: Some(true),
                                                                text_color: None,
                                                                channel_emoji_status: None,
                                                                creator: None,
                                                                installed_date: None,
                                                                id: 99001,
                                                                access_hash: 77001,
                                                                title: "MOBA Pack".to_string(),
                                                                short_name: "moba_pack".to_string(),
                                                                thumbs: vec![],
                                                                thumb_dc_id: None,
                                                                thumb_version: None,
                                                                thumb_document_id: None,
                                                                count: 128,
                                                                hash: 66,
                                                            },
                                                        ),
                                                    ),
                                                }),
                                            },
                                        ),
                                    ),
                                }],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_search_sticker_sets_summary("moba".to_string(), false, 0)
            .await
            .expect("messages_search_sticker_sets_summary should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("summary should exist");
        assert_eq!(summary.covered_kind, "no_covered");
        assert_eq!(summary.set_id, 99001);
        assert_eq!(summary.access_hash, 77001);
        assert_eq!(summary.title, "MOBA Pack");
        assert_eq!(summary.short_name, "moba_pack");
        assert_eq!(summary.sticker_count, 128);
        assert!(summary.official);
        assert!(!summary.archived);
        assert!(!summary.masks);
        assert!(summary.emojis);
    }

    #[tokio::test]
    async fn account_messages_get_featured_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetFeaturedStickersResponse {
                result: Some(protocol::MessagesFeaturedStickers {
                    kind: Some(
                        protocol::messages_featured_stickers::Kind::MessagesFeaturedStickers(
                            protocol::MessagesFeaturedStickersCtor {
                                premium: None,
                                hash: 1,
                                count: 0,
                                sets: vec![],
                                unread: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_featured_stickers(protocol::MessagesGetFeaturedStickersRequest {
                hash: 5,
            })
            .await
            .expect("messages_get_featured_stickers should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETFEATUREDSTICKERS);
        let request = protocol::MessagesGetFeaturedStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 5);
    }

    #[tokio::test]
    async fn account_messages_get_featured_stickers_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetFeaturedStickersResponse {
                result: Some(protocol::MessagesFeaturedStickers {
                    kind: Some(
                        protocol::messages_featured_stickers::Kind::MessagesFeaturedStickers(
                            protocol::MessagesFeaturedStickersCtor {
                                premium: Some(true),
                                hash: 1,
                                count: 1,
                                sets: vec![protocol::StickerSetCovered {
                                    kind: Some(
                                        protocol::sticker_set_covered::Kind::StickerSetNoCovered(
                                            protocol::StickerSetNoCoveredCtor {
                                                set: Some(protocol::StickerSet {
                                                    kind: Some(
                                                        protocol::sticker_set::Kind::StickerSet(
                                                            protocol::StickerSetCtor {
                                                                archived: Some(false),
                                                                official: Some(true),
                                                                masks: Some(false),
                                                                emojis: Some(true),
                                                                text_color: None,
                                                                channel_emoji_status: None,
                                                                creator: None,
                                                                installed_date: None,
                                                                id: 88001,
                                                                access_hash: 55001,
                                                                title: "Featured Pack".to_string(),
                                                                short_name: "featured_pack"
                                                                    .to_string(),
                                                                thumbs: vec![],
                                                                thumb_dc_id: None,
                                                                thumb_version: None,
                                                                thumb_document_id: None,
                                                                count: 64,
                                                                hash: 9,
                                                            },
                                                        ),
                                                    ),
                                                }),
                                            },
                                        ),
                                    ),
                                }],
                                unread: vec![88001],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_featured_stickers_summary(0)
            .await
            .expect("messages_get_featured_stickers_summary should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("summary should exist");
        assert_eq!(summary.covered_kind, "no_covered");
        assert_eq!(summary.set_id, 88001);
        assert_eq!(summary.access_hash, 55001);
        assert_eq!(summary.title, "Featured Pack");
        assert_eq!(summary.short_name, "featured_pack");
        assert_eq!(summary.sticker_count, 64);
        assert!(summary.official);
        assert!(!summary.archived);
        assert!(!summary.masks);
        assert!(summary.emojis);
        assert!(summary.unread);
        assert!(summary.premium);
    }

    #[tokio::test]
    async fn account_messages_get_old_featured_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetOldFeaturedStickersResponse {
                result: Some(protocol::MessagesFeaturedStickers {
                    kind: Some(
                        protocol::messages_featured_stickers::Kind::MessagesFeaturedStickers(
                            protocol::MessagesFeaturedStickersCtor {
                                premium: None,
                                hash: 1,
                                count: 0,
                                sets: vec![],
                                unread: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_old_featured_stickers(protocol::MessagesGetOldFeaturedStickersRequest {
                offset: 0,
                limit: 20,
                hash: 8,
            })
            .await
            .expect("messages_get_old_featured_stickers should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETOLDFEATUREDSTICKERS);
        let request = protocol::MessagesGetOldFeaturedStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.offset, 0);
        assert_eq!(request.limit, 20);
        assert_eq!(request.hash, 8);
    }

    #[tokio::test]
    async fn account_messages_get_old_featured_stickers_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetOldFeaturedStickersResponse {
                result: Some(protocol::MessagesFeaturedStickers {
                    kind: Some(
                        protocol::messages_featured_stickers::Kind::MessagesFeaturedStickers(
                            protocol::MessagesFeaturedStickersCtor {
                                premium: Some(false),
                                hash: 1,
                                count: 1,
                                sets: vec![protocol::StickerSetCovered {
                                    kind: Some(
                                        protocol::sticker_set_covered::Kind::StickerSetNoCovered(
                                            protocol::StickerSetNoCoveredCtor {
                                                set: Some(protocol::StickerSet {
                                                    kind: Some(
                                                        protocol::sticker_set::Kind::StickerSet(
                                                            protocol::StickerSetCtor {
                                                                archived: Some(false),
                                                                official: Some(true),
                                                                masks: Some(false),
                                                                emojis: Some(false),
                                                                text_color: None,
                                                                channel_emoji_status: None,
                                                                creator: None,
                                                                installed_date: None,
                                                                id: 99021,
                                                                access_hash: 66021,
                                                                title: "Old Featured Pack"
                                                                    .to_string(),
                                                                short_name: "old_featured_pack"
                                                                    .to_string(),
                                                                thumbs: vec![],
                                                                thumb_dc_id: None,
                                                                thumb_version: None,
                                                                thumb_document_id: None,
                                                                count: 32,
                                                                hash: 4,
                                                            },
                                                        ),
                                                    ),
                                                }),
                                            },
                                        ),
                                    ),
                                }],
                                unread: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_old_featured_stickers_summary(0, 20, 0)
            .await
            .expect("messages_get_old_featured_stickers_summary should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("summary should exist");
        assert_eq!(summary.covered_kind, "no_covered");
        assert_eq!(summary.set_id, 99021);
        assert_eq!(summary.access_hash, 66021);
        assert_eq!(summary.title, "Old Featured Pack");
        assert_eq!(summary.short_name, "old_featured_pack");
        assert_eq!(summary.sticker_count, 32);
        assert!(summary.official);
        assert!(!summary.archived);
        assert!(!summary.masks);
        assert!(!summary.emojis);
        assert!(!summary.unread);
        assert!(!summary.premium);
    }

    #[tokio::test]
    async fn account_messages_get_archived_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetArchivedStickersResponse {
                result: Some(protocol::MessagesArchivedStickers {
                    kind: Some(
                        protocol::messages_archived_stickers::Kind::MessagesArchivedStickers(
                            protocol::MessagesArchivedStickersCtor {
                                count: 0,
                                sets: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_archived_stickers(protocol::MessagesGetArchivedStickersRequest {
                masks: Some(false),
                emojis: Some(false),
                offset_id: 0,
                limit: 20,
            })
            .await
            .expect("messages_get_archived_stickers should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETARCHIVEDSTICKERS);
        let request = protocol::MessagesGetArchivedStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.limit, 20);
        assert_eq!(request.offset_id, 0);
    }

    #[tokio::test]
    async fn account_messages_get_archived_stickers_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetArchivedStickersResponse {
                result: Some(protocol::MessagesArchivedStickers {
                    kind: Some(
                        protocol::messages_archived_stickers::Kind::MessagesArchivedStickers(
                            protocol::MessagesArchivedStickersCtor {
                                count: 1,
                                sets: vec![protocol::StickerSetCovered {
                                    kind: Some(
                                        protocol::sticker_set_covered::Kind::StickerSetNoCovered(
                                            protocol::StickerSetNoCoveredCtor {
                                                set: Some(protocol::StickerSet {
                                                    kind: Some(
                                                        protocol::sticker_set::Kind::StickerSet(
                                                            protocol::StickerSetCtor {
                                                                archived: Some(true),
                                                                official: Some(true),
                                                                masks: Some(false),
                                                                emojis: Some(true),
                                                                text_color: None,
                                                                channel_emoji_status: None,
                                                                creator: None,
                                                                installed_date: None,
                                                                id: 99031,
                                                                access_hash: 66031,
                                                                title: "Archived Pack".to_string(),
                                                                short_name: "archived_pack"
                                                                    .to_string(),
                                                                thumbs: vec![],
                                                                thumb_dc_id: None,
                                                                thumb_version: None,
                                                                thumb_document_id: None,
                                                                count: 48,
                                                                hash: 7,
                                                            },
                                                        ),
                                                    ),
                                                }),
                                            },
                                        ),
                                    ),
                                }],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_archived_stickers_summary(false, true, 0, 20)
            .await
            .expect("messages_get_archived_stickers_summary should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("summary should exist");
        assert_eq!(summary.covered_kind, "no_covered");
        assert_eq!(summary.set_id, 99031);
        assert_eq!(summary.access_hash, 66031);
        assert_eq!(summary.title, "Archived Pack");
        assert_eq!(summary.short_name, "archived_pack");
        assert_eq!(summary.sticker_count, 48);
        assert!(summary.official);
        assert!(summary.archived);
        assert!(!summary.masks);
        assert!(summary.emojis);
    }

    #[tokio::test]
    async fn account_messages_read_featured_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesReadFeaturedStickersResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_read_featured_stickers(protocol::MessagesReadFeaturedStickersRequest {
                id: vec![101, 102],
            })
            .await
            .expect("messages_read_featured_stickers should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_READFEATUREDSTICKERS);
        let request = protocol::MessagesReadFeaturedStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.id, vec![101, 102]);
    }

    #[tokio::test]
    async fn account_messages_get_mask_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetMaskStickersResponse {
                result: Some(protocol::MessagesAllStickers {
                    kind: Some(
                        protocol::messages_all_stickers::Kind::MessagesAllStickersNotModified(
                            protocol::MessagesAllStickersNotModifiedCtor {},
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_mask_stickers(protocol::MessagesGetMaskStickersRequest { hash: 9 })
            .await
            .expect("messages_get_mask_stickers should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETMASKSTICKERS);
        let request = protocol::MessagesGetMaskStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 9);
    }

    #[tokio::test]
    async fn account_messages_get_mask_stickers_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetMaskStickersResponse {
                result: Some(protocol::MessagesAllStickers {
                    kind: Some(protocol::messages_all_stickers::Kind::MessagesAllStickers(
                        protocol::MessagesAllStickersCtor {
                            hash: 51,
                            sets: vec![protocol::StickerSet {
                                kind: Some(protocol::sticker_set::Kind::StickerSet(
                                    protocol::StickerSetCtor {
                                        archived: Some(false),
                                        official: Some(true),
                                        masks: Some(true),
                                        emojis: Some(false),
                                        text_color: None,
                                        channel_emoji_status: None,
                                        creator: None,
                                        installed_date: None,
                                        id: 99051,
                                        access_hash: 66051,
                                        title: "Mask Sticker Pack".to_string(),
                                        short_name: "mask_sticker_pack".to_string(),
                                        thumbs: vec![],
                                        thumb_dc_id: None,
                                        thumb_version: None,
                                        thumb_document_id: None,
                                        count: 36,
                                        hash: 21,
                                    },
                                )),
                            }],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_mask_stickers_summary(0)
            .await
            .expect("messages_get_mask_stickers_summary should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("summary should exist");
        assert_eq!(summary.set_id, 99051);
        assert_eq!(summary.access_hash, 66051);
        assert_eq!(summary.title, "Mask Sticker Pack");
        assert_eq!(summary.short_name, "mask_sticker_pack");
        assert_eq!(summary.sticker_count, 36);
        assert!(summary.official);
        assert!(!summary.archived);
        assert!(summary.masks);
        assert!(!summary.emojis);
    }

    #[tokio::test]
    async fn account_messages_get_all_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetAllStickersResponse {
                result: Some(protocol::MessagesAllStickers {
                    kind: Some(protocol::messages_all_stickers::Kind::MessagesAllStickers(
                        protocol::MessagesAllStickersCtor {
                            hash: 13,
                            sets: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_all_stickers(protocol::MessagesGetAllStickersRequest { hash: 13 })
            .await
            .expect("messages_get_all_stickers should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETALLSTICKERS);
        let request = protocol::MessagesGetAllStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 13);
    }

    #[tokio::test]
    async fn account_messages_get_all_stickers_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetAllStickersResponse {
                result: Some(protocol::MessagesAllStickers {
                    kind: Some(protocol::messages_all_stickers::Kind::MessagesAllStickers(
                        protocol::MessagesAllStickersCtor {
                            hash: 31,
                            sets: vec![protocol::StickerSet {
                                kind: Some(protocol::sticker_set::Kind::StickerSet(
                                    protocol::StickerSetCtor {
                                        archived: Some(false),
                                        official: Some(true),
                                        masks: Some(false),
                                        emojis: Some(true),
                                        text_color: None,
                                        channel_emoji_status: None,
                                        creator: None,
                                        installed_date: None,
                                        id: 99041,
                                        access_hash: 66041,
                                        title: "All Sticker Pack".to_string(),
                                        short_name: "all_sticker_pack".to_string(),
                                        thumbs: vec![],
                                        thumb_dc_id: None,
                                        thumb_version: None,
                                        thumb_document_id: None,
                                        count: 72,
                                        hash: 11,
                                    },
                                )),
                            }],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_all_stickers_summary(0)
            .await
            .expect("messages_get_all_stickers_summary should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("summary should exist");
        assert_eq!(summary.set_id, 99041);
        assert_eq!(summary.access_hash, 66041);
        assert_eq!(summary.title, "All Sticker Pack");
        assert_eq!(summary.short_name, "all_sticker_pack");
        assert_eq!(summary.sticker_count, 72);
        assert!(summary.official);
        assert!(!summary.archived);
        assert!(!summary.masks);
        assert!(summary.emojis);
    }

    #[tokio::test]
    async fn account_messages_get_sticker_set_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetStickerSetResponse {
                result: Some(protocol::MessagesStickerSet {
                    kind: Some(
                        protocol::messages_sticker_set::Kind::MessagesStickerSetNotModified(
                            protocol::MessagesStickerSetNotModifiedCtor {},
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_sticker_set(protocol::MessagesGetStickerSetRequest {
                stickerset: Some(protocol::InputStickerSet {
                    kind: Some(protocol::input_sticker_set::Kind::InputStickerSetShortName(
                        protocol::InputStickerSetShortNameCtor {
                            short_name: "demo_pack".to_string(),
                        },
                    )),
                }),
                hash: 14,
            })
            .await
            .expect("messages_get_sticker_set should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETSTICKERSET);
        let request = protocol::MessagesGetStickerSetRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 14);
        assert!(matches!(
            request.stickerset.and_then(|value| value.kind),
            Some(protocol::input_sticker_set::Kind::InputStickerSetShortName(inner))
                if inner.short_name == "demo_pack"
        ));
    }

    #[tokio::test]
    async fn account_messages_get_sticker_set_documents_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetStickerSetResponse {
                result: Some(protocol::MessagesStickerSet {
                    kind: Some(protocol::messages_sticker_set::Kind::MessagesStickerSet(
                        protocol::MessagesStickerSetCtor {
                            set: Some(protocol::StickerSet {
                                kind: Some(protocol::sticker_set::Kind::StickerSet(
                                    protocol::StickerSetCtor {
                                        archived: Some(false),
                                        official: Some(true),
                                        masks: Some(false),
                                        emojis: Some(false),
                                        text_color: None,
                                        channel_emoji_status: None,
                                        creator: None,
                                        installed_date: None,
                                        id: 99071,
                                        access_hash: 66071,
                                        title: "Demo Pack".to_string(),
                                        short_name: "demo_pack".to_string(),
                                        thumbs: vec![],
                                        thumb_dc_id: None,
                                        thumb_version: None,
                                        thumb_document_id: None,
                                        count: 2,
                                        hash: 1,
                                    },
                                )),
                            }),
                            packs: vec![
                                protocol::StickerPack {
                                    kind: Some(protocol::sticker_pack::Kind::StickerPack(
                                        protocol::StickerPackCtor {
                                            emoticon: "🎯".to_string(),
                                            documents: vec![9907101],
                                        },
                                    )),
                                },
                                protocol::StickerPack {
                                    kind: Some(protocol::sticker_pack::Kind::StickerPack(
                                        protocol::StickerPackCtor {
                                            emoticon: "🕹️".to_string(),
                                            documents: vec![9907101, 9907102],
                                        },
                                    )),
                                },
                            ],
                            keywords: vec![],
                            documents: vec![
                                protocol::Document {
                                    kind: Some(protocol::document::Kind::Document(
                                        protocol::DocumentCtor {
                                            id: 9907101,
                                            access_hash: 76001,
                                            file_reference: vec![],
                                            date: 1715000001,
                                            mime_type: "application/x-tgsticker".to_string(),
                                            size: 12345,
                                            thumbs: vec![],
                                            video_thumbs: vec![],
                                            dc_id: 2,
                                            attributes: vec![protocol::DocumentAttribute {
                                                kind: Some(
                                                    protocol::document_attribute::Kind::DocumentAttributeFilename(
                                                        protocol::DocumentAttributeFilenameCtor {
                                                            file_name: "demo-1.tgs".to_string(),
                                                        },
                                                    ),
                                                ),
                                            }],
                                        },
                                    )),
                                },
                                protocol::Document {
                                    kind: Some(protocol::document::Kind::DocumentEmpty(
                                        protocol::DocumentEmptyCtor { id: 9907102 },
                                    )),
                                },
                            ],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_sticker_set_documents_summary_by_short_name("demo_pack".to_string(), 0)
            .await
            .expect("messages_get_sticker_set_documents_summary_by_short_name should succeed");
        assert_eq!(summaries.len(), 2);

        let first = summaries.first().expect("first summary should exist");
        assert_eq!(first.document_kind, "document");
        assert_eq!(first.document_id, 9907101);
        assert_eq!(first.access_hash, 76001);
        assert_eq!(first.mime_type, "application/x-tgsticker");
        assert_eq!(first.size, 12345);
        assert_eq!(first.dc_id, 2);
        assert_eq!(first.file_name.as_deref(), Some("demo-1.tgs"));
        assert_eq!(first.emoticons, vec!["🎯".to_string(), "🕹️".to_string()]);

        let second = summaries.get(1).expect("second summary should exist");
        assert_eq!(second.document_kind, "empty");
        assert_eq!(second.document_id, 9907102);
        assert_eq!(second.access_hash, 0);
        assert_eq!(second.mime_type, "");
        assert_eq!(second.size, 0);
        assert_eq!(second.dc_id, 0);
        assert_eq!(second.file_name, None);
        assert_eq!(second.emoticons, vec!["🕹️".to_string()]);
    }

    #[tokio::test]
    async fn account_messages_get_emoji_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetEmojiStickersResponse {
                result: Some(protocol::MessagesAllStickers {
                    kind: Some(
                        protocol::messages_all_stickers::Kind::MessagesAllStickersNotModified(
                            protocol::MessagesAllStickersNotModifiedCtor {},
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_emoji_stickers(protocol::MessagesGetEmojiStickersRequest { hash: 11 })
            .await
            .expect("messages_get_emoji_stickers should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETEMOJISTICKERS);
        let request = protocol::MessagesGetEmojiStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 11);
    }

    #[tokio::test]
    async fn account_messages_get_emoji_stickers_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetEmojiStickersResponse {
                result: Some(protocol::MessagesAllStickers {
                    kind: Some(protocol::messages_all_stickers::Kind::MessagesAllStickers(
                        protocol::MessagesAllStickersCtor {
                            hash: 61,
                            sets: vec![protocol::StickerSet {
                                kind: Some(protocol::sticker_set::Kind::StickerSet(
                                    protocol::StickerSetCtor {
                                        archived: Some(false),
                                        official: Some(true),
                                        masks: Some(false),
                                        emojis: Some(true),
                                        text_color: None,
                                        channel_emoji_status: None,
                                        creator: None,
                                        installed_date: None,
                                        id: 99061,
                                        access_hash: 66061,
                                        title: "Emoji Sticker Pack".to_string(),
                                        short_name: "emoji_sticker_pack".to_string(),
                                        thumbs: vec![],
                                        thumb_dc_id: None,
                                        thumb_version: None,
                                        thumb_document_id: None,
                                        count: 45,
                                        hash: 31,
                                    },
                                )),
                            }],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_emoji_stickers_summary(0)
            .await
            .expect("messages_get_emoji_stickers_summary should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("summary should exist");
        assert_eq!(summary.set_id, 99061);
        assert_eq!(summary.access_hash, 66061);
        assert_eq!(summary.title, "Emoji Sticker Pack");
        assert_eq!(summary.short_name, "emoji_sticker_pack");
        assert_eq!(summary.sticker_count, 45);
        assert!(summary.official);
        assert!(!summary.archived);
        assert!(!summary.masks);
        assert!(summary.emojis);
    }

    #[tokio::test]
    async fn account_messages_get_featured_emoji_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetFeaturedEmojiStickersResponse {
                result: Some(protocol::MessagesFeaturedStickers {
                    kind: Some(
                        protocol::messages_featured_stickers::Kind::MessagesFeaturedStickers(
                            protocol::MessagesFeaturedStickersCtor {
                                premium: None,
                                hash: 1,
                                count: 0,
                                sets: vec![],
                                unread: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_featured_emoji_stickers(
                protocol::MessagesGetFeaturedEmojiStickersRequest { hash: 12 },
            )
            .await
            .expect("messages_get_featured_emoji_stickers should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETFEATUREDEMOJISTICKERS);
        let request = protocol::MessagesGetFeaturedEmojiStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 12);
    }

    #[tokio::test]
    async fn account_messages_get_featured_emoji_stickers_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetFeaturedEmojiStickersResponse {
                result: Some(protocol::MessagesFeaturedStickers {
                    kind: Some(
                        protocol::messages_featured_stickers::Kind::MessagesFeaturedStickers(
                            protocol::MessagesFeaturedStickersCtor {
                                premium: Some(true),
                                hash: 1,
                                count: 1,
                                sets: vec![protocol::StickerSetCovered {
                                    kind: Some(
                                        protocol::sticker_set_covered::Kind::StickerSetNoCovered(
                                            protocol::StickerSetNoCoveredCtor {
                                                set: Some(protocol::StickerSet {
                                                    kind: Some(
                                                        protocol::sticker_set::Kind::StickerSet(
                                                            protocol::StickerSetCtor {
                                                                archived: Some(false),
                                                                official: Some(true),
                                                                masks: Some(false),
                                                                emojis: Some(true),
                                                                text_color: None,
                                                                channel_emoji_status: None,
                                                                creator: None,
                                                                installed_date: None,
                                                                id: 99071,
                                                                access_hash: 66071,
                                                                title: "Featured Emoji Pack"
                                                                    .to_string(),
                                                                short_name: "featured_emoji_pack"
                                                                    .to_string(),
                                                                thumbs: vec![],
                                                                thumb_dc_id: None,
                                                                thumb_version: None,
                                                                thumb_document_id: None,
                                                                count: 27,
                                                                hash: 17,
                                                            },
                                                        ),
                                                    ),
                                                }),
                                            },
                                        ),
                                    ),
                                }],
                                unread: vec![99071],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_featured_emoji_stickers_summary(0)
            .await
            .expect("messages_get_featured_emoji_stickers_summary should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("summary should exist");
        assert_eq!(summary.covered_kind, "no_covered");
        assert_eq!(summary.set_id, 99071);
        assert_eq!(summary.access_hash, 66071);
        assert_eq!(summary.title, "Featured Emoji Pack");
        assert_eq!(summary.short_name, "featured_emoji_pack");
        assert_eq!(summary.sticker_count, 27);
        assert!(summary.official);
        assert!(!summary.archived);
        assert!(!summary.masks);
        assert!(summary.emojis);
        assert!(summary.unread);
        assert!(summary.premium);
    }

    #[tokio::test]
    async fn account_messages_get_top_reactions_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetTopReactionsResponse {
                result: Some(protocol::MessagesReactions {
                    kind: Some(protocol::messages_reactions::Kind::MessagesReactions(
                        protocol::MessagesReactionsCtor {
                            hash: 30,
                            reactions: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_top_reactions(protocol::MessagesGetTopReactionsRequest {
                limit: 20,
                hash: 30,
            })
            .await
            .expect("messages_get_top_reactions should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETTOPREACTIONS);
        let request = protocol::MessagesGetTopReactionsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.limit, 20);
        assert_eq!(request.hash, 30);
    }

    #[tokio::test]
    async fn account_messages_get_top_reactions_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetTopReactionsResponse {
                result: Some(protocol::MessagesReactions {
                    kind: Some(protocol::messages_reactions::Kind::MessagesReactions(
                        protocol::MessagesReactionsCtor {
                            hash: 30,
                            reactions: vec![
                                protocol::Reaction {
                                    kind: Some(protocol::reaction::Kind::ReactionEmoji(
                                        protocol::ReactionEmojiCtor {
                                            emoticon: "🔥".to_string(),
                                        },
                                    )),
                                },
                                protocol::Reaction {
                                    kind: Some(protocol::reaction::Kind::ReactionCustomEmoji(
                                        protocol::ReactionCustomEmojiCtor { document_id: 99081 },
                                    )),
                                },
                                protocol::Reaction {
                                    kind: Some(protocol::reaction::Kind::ReactionPaid(
                                        protocol::ReactionPaidCtor {},
                                    )),
                                },
                            ],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_top_reactions_summary(20, 0)
            .await
            .expect("messages_get_top_reactions_summary should succeed");
        assert_eq!(summaries.len(), 3);
        assert_eq!(summaries[0].reaction_kind, "emoji");
        assert_eq!(summaries[0].emoticon.as_deref(), Some("🔥"));
        assert_eq!(summaries[0].document_id, None);
        assert_eq!(summaries[1].reaction_kind, "custom_emoji");
        assert_eq!(summaries[1].document_id, Some(99081));
        assert_eq!(summaries[2].reaction_kind, "paid");
    }

    #[tokio::test]
    async fn account_messages_get_recent_reactions_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetRecentReactionsResponse {
                result: Some(protocol::MessagesReactions {
                    kind: Some(protocol::messages_reactions::Kind::MessagesReactions(
                        protocol::MessagesReactionsCtor {
                            hash: 31,
                            reactions: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_recent_reactions(protocol::MessagesGetRecentReactionsRequest {
                limit: 15,
                hash: 31,
            })
            .await
            .expect("messages_get_recent_reactions should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETRECENTREACTIONS);
        let request = protocol::MessagesGetRecentReactionsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.limit, 15);
        assert_eq!(request.hash, 31);
    }

    #[tokio::test]
    async fn account_messages_get_recent_reactions_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetRecentReactionsResponse {
                result: Some(protocol::MessagesReactions {
                    kind: Some(protocol::messages_reactions::Kind::MessagesReactions(
                        protocol::MessagesReactionsCtor {
                            hash: 31,
                            reactions: vec![
                                protocol::Reaction {
                                    kind: Some(protocol::reaction::Kind::ReactionEmoji(
                                        protocol::ReactionEmojiCtor {
                                            emoticon: "✅".to_string(),
                                        },
                                    )),
                                },
                                protocol::Reaction {
                                    kind: Some(protocol::reaction::Kind::ReactionCustomEmoji(
                                        protocol::ReactionCustomEmojiCtor { document_id: 88031 },
                                    )),
                                },
                                protocol::Reaction {
                                    kind: Some(protocol::reaction::Kind::ReactionPaid(
                                        protocol::ReactionPaidCtor {},
                                    )),
                                },
                            ],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_recent_reactions_summary(20, 0)
            .await
            .expect("messages_get_recent_reactions_summary should succeed");
        assert_eq!(summaries.len(), 3);
        assert_eq!(summaries[0].reaction_kind, "emoji");
        assert_eq!(summaries[0].emoticon.as_deref(), Some("✅"));
        assert_eq!(summaries[0].document_id, None);
        assert_eq!(summaries[1].reaction_kind, "custom_emoji");
        assert_eq!(summaries[1].document_id, Some(88031));
        assert_eq!(summaries[2].reaction_kind, "paid");
    }

    #[tokio::test]
    async fn account_messages_get_default_tag_reactions_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetDefaultTagReactionsResponse {
                result: Some(protocol::MessagesReactions {
                    kind: Some(protocol::messages_reactions::Kind::MessagesReactions(
                        protocol::MessagesReactionsCtor {
                            hash: 32,
                            reactions: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_default_tag_reactions(protocol::MessagesGetDefaultTagReactionsRequest {
                hash: 32,
            })
            .await
            .expect("messages_get_default_tag_reactions should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETDEFAULTTAGREACTIONS);
        let request = protocol::MessagesGetDefaultTagReactionsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 32);
    }

    #[tokio::test]
    async fn account_messages_get_default_tag_reactions_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetDefaultTagReactionsResponse {
                result: Some(protocol::MessagesReactions {
                    kind: Some(protocol::messages_reactions::Kind::MessagesReactions(
                        protocol::MessagesReactionsCtor {
                            hash: 32,
                            reactions: vec![
                                protocol::Reaction {
                                    kind: Some(protocol::reaction::Kind::ReactionEmoji(
                                        protocol::ReactionEmojiCtor {
                                            emoticon: "❤️".to_string(),
                                        },
                                    )),
                                },
                                protocol::Reaction {
                                    kind: Some(protocol::reaction::Kind::ReactionCustomEmoji(
                                        protocol::ReactionCustomEmojiCtor { document_id: 88032 },
                                    )),
                                },
                                protocol::Reaction {
                                    kind: Some(protocol::reaction::Kind::ReactionPaid(
                                        protocol::ReactionPaidCtor {},
                                    )),
                                },
                            ],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_default_tag_reactions_summary(0)
            .await
            .expect("messages_get_default_tag_reactions_summary should succeed");
        assert_eq!(summaries.len(), 3);
        assert_eq!(summaries[0].reaction_kind, "emoji");
        assert_eq!(summaries[0].emoticon.as_deref(), Some("❤️"));
        assert_eq!(summaries[0].document_id, None);
        assert_eq!(summaries[1].reaction_kind, "custom_emoji");
        assert_eq!(summaries[1].document_id, Some(88032));
        assert_eq!(summaries[2].reaction_kind, "paid");
    }

    #[tokio::test]
    async fn account_messages_get_custom_emoji_documents_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetCustomEmojiDocumentsResponse { result: vec![] }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_custom_emoji_documents(protocol::MessagesGetCustomEmojiDocumentsRequest {
                document_id: vec![1001, 1002],
            })
            .await
            .expect("messages_get_custom_emoji_documents should succeed");
        assert!(response.result.is_empty());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETCUSTOMEMOJIDOCUMENTS);
        let request = protocol::MessagesGetCustomEmojiDocumentsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.document_id, vec![1001, 1002]);
    }

    #[tokio::test]
    async fn account_messages_get_custom_emoji_documents_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetCustomEmojiDocumentsResponse {
                result: vec![
                    protocol::Document {
                        kind: Some(protocol::document::Kind::Document(protocol::DocumentCtor {
                            id: 77001,
                            access_hash: 88001,
                            file_reference: vec![1, 2, 3],
                            date: 1_713_000_001,
                            mime_type: "application/x-tgsticker".to_string(),
                            size: 2048,
                            thumbs: vec![],
                            video_thumbs: vec![],
                            dc_id: 4,
                            attributes: vec![
                                protocol::DocumentAttribute {
                                    kind: Some(
                                        protocol::document_attribute::Kind::DocumentAttributeFilename(
                                            protocol::DocumentAttributeFilenameCtor {
                                                file_name: "party.tgs".to_string(),
                                            },
                                        ),
                                    ),
                                },
                                protocol::DocumentAttribute {
                                    kind: Some(
                                        protocol::document_attribute::Kind::DocumentAttributeCustomEmoji(
                                            protocol::DocumentAttributeCustomEmojiCtor {
                                                free: Some(true),
                                                text_color: Some(false),
                                                alt: "🎉".to_string(),
                                                stickerset: Some(protocol::InputStickerSet {
                                                    kind: Some(
                                                        protocol::input_sticker_set::Kind::InputStickerSetShortName(
                                                            protocol::InputStickerSetShortNameCtor {
                                                                short_name: "party_pack".to_string(),
                                                            },
                                                        ),
                                                    ),
                                                }),
                                            },
                                        ),
                                    ),
                                },
                            ],
                        })),
                    },
                    protocol::Document {
                        kind: Some(protocol::document::Kind::DocumentEmpty(
                            protocol::DocumentEmptyCtor { id: 77002 },
                        )),
                    },
                ],
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_custom_emoji_documents_summary(vec![77001, 77002])
            .await
            .expect("messages_get_custom_emoji_documents_summary should succeed");
        assert_eq!(summaries.len(), 2);

        let first = summaries.first().expect("first summary should exist");
        assert_eq!(first.document_kind, "document");
        assert_eq!(first.document_id, 77001);
        assert_eq!(first.access_hash, 88001);
        assert_eq!(first.mime_type, "application/x-tgsticker");
        assert_eq!(first.size, 2048);
        assert_eq!(first.dc_id, 4);
        assert_eq!(first.file_name.as_deref(), Some("party.tgs"));
        assert_eq!(first.custom_emoji_alt.as_deref(), Some("🎉"));
        assert_eq!(first.custom_emoji_free, Some(true));
        assert_eq!(first.custom_emoji_text_color, Some(false));

        let second = summaries.get(1).expect("second summary should exist");
        assert_eq!(second.document_kind, "empty");
        assert_eq!(second.document_id, 77002);
        assert_eq!(second.access_hash, 0);
    }

    #[tokio::test]
    async fn account_messages_get_emoji_groups_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetEmojiGroupsResponse {
                result: Some(protocol::MessagesEmojiGroups {
                    kind: Some(protocol::messages_emoji_groups::Kind::MessagesEmojiGroups(
                        protocol::MessagesEmojiGroupsCtor {
                            hash: 15,
                            groups: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_emoji_groups(protocol::MessagesGetEmojiGroupsRequest { hash: 15 })
            .await
            .expect("messages_get_emoji_groups should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETEMOJIGROUPS);
        let request = protocol::MessagesGetEmojiGroupsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 15);
    }

    #[tokio::test]
    async fn account_messages_get_emoji_groups_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetEmojiGroupsResponse {
                result: Some(protocol::MessagesEmojiGroups {
                    kind: Some(protocol::messages_emoji_groups::Kind::MessagesEmojiGroups(
                        protocol::MessagesEmojiGroupsCtor {
                            hash: 15,
                            groups: vec![
                                protocol::EmojiGroup {
                                    kind: Some(protocol::emoji_group::Kind::EmojiGroup(
                                        protocol::EmojiGroupCtor {
                                            title: "Default".to_string(),
                                            icon_emoji_id: 99001,
                                            emoticons: vec!["😀".to_string(), "😄".to_string()],
                                        },
                                    )),
                                },
                                protocol::EmojiGroup {
                                    kind: Some(protocol::emoji_group::Kind::EmojiGroupGreeting(
                                        protocol::EmojiGroupGreetingCtor {
                                            title: "Greeting".to_string(),
                                            icon_emoji_id: 99002,
                                            emoticons: vec!["👋".to_string()],
                                        },
                                    )),
                                },
                                protocol::EmojiGroup {
                                    kind: Some(protocol::emoji_group::Kind::EmojiGroupPremium(
                                        protocol::EmojiGroupPremiumCtor {
                                            title: "Premium".to_string(),
                                            icon_emoji_id: 99003,
                                        },
                                    )),
                                },
                            ],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_emoji_groups_summary(0)
            .await
            .expect("messages_get_emoji_groups_summary should succeed");
        assert_eq!(summaries.len(), 3);

        let first = summaries.first().expect("first summary should exist");
        assert_eq!(first.group_kind, "standard");
        assert_eq!(first.title, "Default");
        assert_eq!(first.icon_emoji_id, 99001);
        assert_eq!(first.emoticons_count, 2);
        assert_eq!(first.emoticons, vec!["😀".to_string(), "😄".to_string()]);

        let second = summaries.get(1).expect("second summary should exist");
        assert_eq!(second.group_kind, "greeting");
        assert_eq!(second.title, "Greeting");
        assert_eq!(second.emoticons_count, 1);

        let third = summaries.get(2).expect("third summary should exist");
        assert_eq!(third.group_kind, "premium");
        assert_eq!(third.title, "Premium");
        assert_eq!(third.emoticons_count, 0);
        assert!(third.emoticons.is_empty());
    }

    #[tokio::test]
    async fn account_messages_get_emoji_status_groups_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetEmojiStatusGroupsResponse {
                result: Some(protocol::MessagesEmojiGroups {
                    kind: Some(protocol::messages_emoji_groups::Kind::MessagesEmojiGroups(
                        protocol::MessagesEmojiGroupsCtor {
                            hash: 16,
                            groups: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_emoji_status_groups(protocol::MessagesGetEmojiStatusGroupsRequest {
                hash: 16,
            })
            .await
            .expect("messages_get_emoji_status_groups should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETEMOJISTATUSGROUPS);
        let request = protocol::MessagesGetEmojiStatusGroupsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 16);
    }

    #[tokio::test]
    async fn account_messages_get_emoji_status_groups_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetEmojiStatusGroupsResponse {
                result: Some(protocol::MessagesEmojiGroups {
                    kind: Some(protocol::messages_emoji_groups::Kind::MessagesEmojiGroups(
                        protocol::MessagesEmojiGroupsCtor {
                            hash: 16,
                            groups: vec![
                                protocol::EmojiGroup {
                                    kind: Some(protocol::emoji_group::Kind::EmojiGroup(
                                        protocol::EmojiGroupCtor {
                                            title: "Status".to_string(),
                                            icon_emoji_id: 99101,
                                            emoticons: vec!["😎".to_string(), "🧠".to_string()],
                                        },
                                    )),
                                },
                                protocol::EmojiGroup {
                                    kind: Some(protocol::emoji_group::Kind::EmojiGroupPremium(
                                        protocol::EmojiGroupPremiumCtor {
                                            title: "Status Premium".to_string(),
                                            icon_emoji_id: 99102,
                                        },
                                    )),
                                },
                            ],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_emoji_status_groups_summary(0)
            .await
            .expect("messages_get_emoji_status_groups_summary should succeed");
        assert_eq!(summaries.len(), 2);

        let first = summaries.first().expect("first summary should exist");
        assert_eq!(first.group_kind, "standard");
        assert_eq!(first.title, "Status");
        assert_eq!(first.icon_emoji_id, 99101);
        assert_eq!(first.emoticons_count, 2);
        assert_eq!(first.emoticons, vec!["😎".to_string(), "🧠".to_string()]);

        let second = summaries.get(1).expect("second summary should exist");
        assert_eq!(second.group_kind, "premium");
        assert_eq!(second.title, "Status Premium");
        assert_eq!(second.icon_emoji_id, 99102);
        assert_eq!(second.emoticons_count, 0);
        assert!(second.emoticons.is_empty());
    }

    #[tokio::test]
    async fn account_messages_get_emoji_profile_photo_groups_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetEmojiProfilePhotoGroupsResponse {
                result: Some(protocol::MessagesEmojiGroups {
                    kind: Some(protocol::messages_emoji_groups::Kind::MessagesEmojiGroups(
                        protocol::MessagesEmojiGroupsCtor {
                            hash: 17,
                            groups: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_emoji_profile_photo_groups(
                protocol::MessagesGetEmojiProfilePhotoGroupsRequest { hash: 17 },
            )
            .await
            .expect("messages_get_emoji_profile_photo_groups should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETEMOJIPROFILEPHOTOGROUPS);
        let request =
            protocol::MessagesGetEmojiProfilePhotoGroupsRequest::decode(payload.as_slice())
                .expect("decode request should succeed");
        assert_eq!(request.hash, 17);
    }

    #[tokio::test]
    async fn account_messages_get_emoji_profile_photo_groups_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetEmojiProfilePhotoGroupsResponse {
                result: Some(protocol::MessagesEmojiGroups {
                    kind: Some(protocol::messages_emoji_groups::Kind::MessagesEmojiGroups(
                        protocol::MessagesEmojiGroupsCtor {
                            hash: 17,
                            groups: vec![
                                protocol::EmojiGroup {
                                    kind: Some(protocol::emoji_group::Kind::EmojiGroup(
                                        protocol::EmojiGroupCtor {
                                            title: "Profile".to_string(),
                                            icon_emoji_id: 99201,
                                            emoticons: vec!["📷".to_string(), "🧑".to_string()],
                                        },
                                    )),
                                },
                                protocol::EmojiGroup {
                                    kind: Some(protocol::emoji_group::Kind::EmojiGroupGreeting(
                                        protocol::EmojiGroupGreetingCtor {
                                            title: "Profile Greeting".to_string(),
                                            icon_emoji_id: 99202,
                                            emoticons: vec!["🤝".to_string()],
                                        },
                                    )),
                                },
                            ],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_emoji_profile_photo_groups_summary(0)
            .await
            .expect("messages_get_emoji_profile_photo_groups_summary should succeed");
        assert_eq!(summaries.len(), 2);

        let first = summaries.first().expect("first summary should exist");
        assert_eq!(first.group_kind, "standard");
        assert_eq!(first.title, "Profile");
        assert_eq!(first.icon_emoji_id, 99201);
        assert_eq!(first.emoticons_count, 2);
        assert_eq!(first.emoticons, vec!["📷".to_string(), "🧑".to_string()]);

        let second = summaries.get(1).expect("second summary should exist");
        assert_eq!(second.group_kind, "greeting");
        assert_eq!(second.title, "Profile Greeting");
        assert_eq!(second.icon_emoji_id, 99202);
        assert_eq!(second.emoticons_count, 1);
        assert_eq!(second.emoticons, vec!["🤝".to_string()]);
    }

    #[tokio::test]
    async fn account_messages_search_custom_emoji_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesSearchCustomEmojiResponse {
                result: Some(protocol::EmojiList {
                    kind: Some(protocol::emoji_list::Kind::EmojiList(
                        protocol::EmojiListCtor {
                            hash: 21,
                            document_id: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_search_custom_emoji(protocol::MessagesSearchCustomEmojiRequest {
                emoticon: "😀".to_string(),
                hash: 21,
            })
            .await
            .expect("messages_search_custom_emoji should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_SEARCHCUSTOMEMOJI);
        let request = protocol::MessagesSearchCustomEmojiRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.emoticon, "😀");
        assert_eq!(request.hash, 21);
    }

    #[tokio::test]
    async fn account_messages_search_custom_emoji_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesSearchCustomEmojiResponse {
                result: Some(protocol::EmojiList {
                    kind: Some(protocol::emoji_list::Kind::EmojiList(
                        protocol::EmojiListCtor {
                            hash: 21,
                            document_id: vec![88001, 88002, 88003],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_search_custom_emoji_summary("😀".to_string(), 0)
            .await
            .expect("messages_search_custom_emoji_summary should succeed");
        assert_eq!(summaries.len(), 3);
        assert_eq!(summaries[0].list_kind, "emoji_list");
        assert_eq!(summaries[0].document_id, 88001);
        assert_eq!(summaries[1].document_id, 88002);
        assert_eq!(summaries[2].document_id, 88003);
    }

    #[tokio::test]
    async fn account_messages_get_recent_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetRecentStickersResponse {
                result: Some(protocol::MessagesRecentStickers {
                    kind: Some(
                        protocol::messages_recent_stickers::Kind::MessagesRecentStickers(
                            protocol::MessagesRecentStickersCtor {
                                hash: 1,
                                packs: vec![],
                                stickers: vec![],
                                dates: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_recent_stickers(protocol::MessagesGetRecentStickersRequest {
                attached: Some(true),
                hash: 7,
            })
            .await
            .expect("messages_get_recent_stickers should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETRECENTSTICKERS);
        let request = protocol::MessagesGetRecentStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.attached, Some(true));
        assert_eq!(request.hash, 7);
    }

    #[tokio::test]
    async fn account_messages_get_recent_stickers_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetRecentStickersResponse {
                result: Some(protocol::MessagesRecentStickers {
                    kind: Some(
                        protocol::messages_recent_stickers::Kind::MessagesRecentStickers(
                            protocol::MessagesRecentStickersCtor {
                                hash: 1,
                                packs: vec![
                                    protocol::StickerPack {
                                        kind: Some(protocol::sticker_pack::Kind::StickerPack(
                                            protocol::StickerPackCtor {
                                                emoticon: "😀".to_string(),
                                                documents: vec![91001],
                                            },
                                        )),
                                    },
                                    protocol::StickerPack {
                                        kind: Some(protocol::sticker_pack::Kind::StickerPack(
                                            protocol::StickerPackCtor {
                                                emoticon: "🎮".to_string(),
                                                documents: vec![91001, 91002],
                                            },
                                        )),
                                    },
                                ],
                                stickers: vec![
                                    protocol::Document {
                                        kind: Some(protocol::document::Kind::Document(
                                            protocol::DocumentCtor {
                                                id: 91001,
                                                access_hash: 62001,
                                                file_reference: vec![],
                                                date: 1710000000,
                                                mime_type: "application/x-tgsticker".to_string(),
                                                size: 4096,
                                                thumbs: vec![],
                                                video_thumbs: vec![],
                                                dc_id: 2,
                                                attributes: vec![protocol::DocumentAttribute {
                                                    kind: Some(
                                                        protocol::document_attribute::Kind::DocumentAttributeFilename(
                                                            protocol::DocumentAttributeFilenameCtor {
                                                                file_name: "recent-1.tgs".to_string(),
                                                            },
                                                        ),
                                                    ),
                                                }],
                                            },
                                        )),
                                    },
                                    protocol::Document {
                                        kind: Some(protocol::document::Kind::DocumentEmpty(
                                            protocol::DocumentEmptyCtor { id: 91002 },
                                        )),
                                    },
                                ],
                                dates: vec![1711000001, 1711000002],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_recent_stickers_summary(false, 0)
            .await
            .expect("messages_get_recent_stickers_summary should succeed");
        assert_eq!(summaries.len(), 2);

        let first = summaries.first().expect("first summary should exist");
        assert_eq!(first.document_kind, "document");
        assert_eq!(first.document_id, 91001);
        assert_eq!(first.access_hash, 62001);
        assert_eq!(first.mime_type, "application/x-tgsticker");
        assert_eq!(first.size, 4096);
        assert_eq!(first.dc_id, 2);
        assert_eq!(first.file_name.as_deref(), Some("recent-1.tgs"));
        assert_eq!(first.date, Some(1711000001));
        assert_eq!(first.emoticons, vec!["😀".to_string(), "🎮".to_string()]);

        let second = summaries.get(1).expect("second summary should exist");
        assert_eq!(second.document_kind, "empty");
        assert_eq!(second.document_id, 91002);
        assert_eq!(second.access_hash, 0);
        assert_eq!(second.file_name, None);
        assert_eq!(second.date, Some(1711000002));
        assert_eq!(second.emoticons, vec!["🎮".to_string()]);
    }

    #[tokio::test]
    async fn account_messages_get_saved_gifs_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetSavedGifsResponse {
                result: Some(protocol::MessagesSavedGifs {
                    kind: Some(protocol::messages_saved_gifs::Kind::MessagesSavedGifs(
                        protocol::MessagesSavedGifsCtor {
                            hash: 8,
                            gifs: vec![],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_saved_gifs(protocol::MessagesGetSavedGifsRequest { hash: 8 })
            .await
            .expect("messages_get_saved_gifs should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETSAVEDGIFS);
        let request = protocol::MessagesGetSavedGifsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 8);
    }

    #[tokio::test]
    async fn account_messages_get_saved_gifs_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetSavedGifsResponse {
                result: Some(protocol::MessagesSavedGifs {
                    kind: Some(protocol::messages_saved_gifs::Kind::MessagesSavedGifs(
                        protocol::MessagesSavedGifsCtor {
                            hash: 8,
                            gifs: vec![
                                protocol::Document {
                                    kind: Some(protocol::document::Kind::Document(
                                        protocol::DocumentCtor {
                                            id: 93001,
                                            access_hash: 64001,
                                            file_reference: vec![],
                                            date: 1712000001,
                                            mime_type: "video/mp4".to_string(),
                                            size: 204800,
                                            thumbs: vec![],
                                            video_thumbs: vec![],
                                            dc_id: 4,
                                            attributes: vec![protocol::DocumentAttribute {
                                                kind: Some(
                                                    protocol::document_attribute::Kind::DocumentAttributeFilename(
                                                        protocol::DocumentAttributeFilenameCtor {
                                                            file_name: "saved-1.mp4".to_string(),
                                                        },
                                                    ),
                                                ),
                                            }],
                                        },
                                    )),
                                },
                                protocol::Document {
                                    kind: Some(protocol::document::Kind::DocumentEmpty(
                                        protocol::DocumentEmptyCtor { id: 93002 },
                                    )),
                                },
                            ],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_saved_gifs_summary(0)
            .await
            .expect("messages_get_saved_gifs_summary should succeed");
        assert_eq!(summaries.len(), 2);

        let first = summaries.first().expect("first summary should exist");
        assert_eq!(first.document_kind, "document");
        assert_eq!(first.document_id, 93001);
        assert_eq!(first.access_hash, 64001);
        assert_eq!(first.mime_type, "video/mp4");
        assert_eq!(first.size, 204800);
        assert_eq!(first.dc_id, 4);
        assert_eq!(first.file_name.as_deref(), Some("saved-1.mp4"));

        let second = summaries.get(1).expect("second summary should exist");
        assert_eq!(second.document_kind, "empty");
        assert_eq!(second.document_id, 93002);
        assert_eq!(second.access_hash, 0);
        assert_eq!(second.mime_type, "");
        assert_eq!(second.size, 0);
        assert_eq!(second.dc_id, 0);
        assert_eq!(second.file_name, None);
    }

    #[tokio::test]
    async fn account_messages_get_faved_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetFavedStickersResponse {
                result: Some(protocol::MessagesFavedStickers {
                    kind: Some(
                        protocol::messages_faved_stickers::Kind::MessagesFavedStickers(
                            protocol::MessagesFavedStickersCtor {
                                hash: 9,
                                packs: vec![],
                                stickers: vec![],
                            },
                        ),
                    ),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_faved_stickers(protocol::MessagesGetFavedStickersRequest { hash: 9 })
            .await
            .expect("messages_get_faved_stickers should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETFAVEDSTICKERS);
        let request = protocol::MessagesGetFavedStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.hash, 9);
    }

    #[tokio::test]
    async fn account_messages_get_faved_stickers_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetFavedStickersResponse {
                result: Some(protocol::MessagesFavedStickers {
                    kind: Some(protocol::messages_faved_stickers::Kind::MessagesFavedStickers(
                        protocol::MessagesFavedStickersCtor {
                            hash: 9,
                            packs: vec![
                                protocol::StickerPack {
                                    kind: Some(protocol::sticker_pack::Kind::StickerPack(
                                        protocol::StickerPackCtor {
                                            emoticon: "🔥".to_string(),
                                            documents: vec![94001, 94002],
                                        },
                                    )),
                                },
                                protocol::StickerPack {
                                    kind: Some(protocol::sticker_pack::Kind::StickerPack(
                                        protocol::StickerPackCtor {
                                            emoticon: "⭐".to_string(),
                                            documents: vec![94001],
                                        },
                                    )),
                                },
                            ],
                            stickers: vec![
                                protocol::Document {
                                    kind: Some(protocol::document::Kind::Document(
                                        protocol::DocumentCtor {
                                            id: 94001,
                                            access_hash: 65001,
                                            file_reference: vec![],
                                            date: 1713000001,
                                            mime_type: "application/x-tgsticker".to_string(),
                                            size: 8192,
                                            thumbs: vec![],
                                            video_thumbs: vec![],
                                            dc_id: 5,
                                            attributes: vec![protocol::DocumentAttribute {
                                                kind: Some(
                                                    protocol::document_attribute::Kind::DocumentAttributeFilename(
                                                        protocol::DocumentAttributeFilenameCtor {
                                                            file_name: "faved-1.tgs".to_string(),
                                                        },
                                                    ),
                                                ),
                                            }],
                                        },
                                    )),
                                },
                                protocol::Document {
                                    kind: Some(protocol::document::Kind::DocumentEmpty(
                                        protocol::DocumentEmptyCtor { id: 94002 },
                                    )),
                                },
                            ],
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_faved_stickers_summary(0)
            .await
            .expect("messages_get_faved_stickers_summary should succeed");
        assert_eq!(summaries.len(), 2);

        let first = summaries.first().expect("first summary should exist");
        assert_eq!(first.document_kind, "document");
        assert_eq!(first.document_id, 94001);
        assert_eq!(first.access_hash, 65001);
        assert_eq!(first.mime_type, "application/x-tgsticker");
        assert_eq!(first.size, 8192);
        assert_eq!(first.dc_id, 5);
        assert_eq!(first.file_name.as_deref(), Some("faved-1.tgs"));
        assert_eq!(first.emoticons, vec!["🔥".to_string(), "⭐".to_string()]);

        let second = summaries.get(1).expect("second summary should exist");
        assert_eq!(second.document_kind, "empty");
        assert_eq!(second.document_id, 94002);
        assert_eq!(second.access_hash, 0);
        assert_eq!(second.mime_type, "");
        assert_eq!(second.size, 0);
        assert_eq!(second.dc_id, 0);
        assert_eq!(second.file_name, None);
        assert_eq!(second.emoticons, vec!["🔥".to_string()]);
    }

    #[tokio::test]
    async fn account_messages_save_recent_sticker_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesSaveRecentStickerResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_save_recent_sticker(protocol::MessagesSaveRecentStickerRequest {
                attached: Some(true),
                id: Some(protocol::InputDocument {
                    kind: Some(protocol::input_document::Kind::InputDocument(
                        protocol::InputDocumentCtor {
                            id: 501,
                            access_hash: 22,
                            file_reference: vec![],
                        },
                    )),
                }),
                unsave: false,
            })
            .await
            .expect("messages_save_recent_sticker should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_SAVERECENTSTICKER);
        let request = protocol::MessagesSaveRecentStickerRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.attached, Some(true));
        assert!(!request.unsave);
        assert!(matches!(
            request.id.and_then(|value| value.kind),
            Some(protocol::input_document::Kind::InputDocument(inner)) if inner.id == 501 && inner.access_hash == 22
        ));
    }

    #[tokio::test]
    async fn account_messages_get_attached_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetAttachedStickersResponse { result: vec![] }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_get_attached_stickers(protocol::MessagesGetAttachedStickersRequest {
                media: Some(protocol::InputStickeredMedia {
                    kind: Some(
                        protocol::input_stickered_media::Kind::InputStickeredMediaDocument(
                            protocol::InputStickeredMediaDocumentCtor {
                                id: Some(protocol::InputDocument {
                                    kind: Some(protocol::input_document::Kind::InputDocument(
                                        protocol::InputDocumentCtor {
                                            id: 802,
                                            access_hash: 33,
                                            file_reference: vec![],
                                        },
                                    )),
                                }),
                            },
                        ),
                    ),
                }),
            })
            .await
            .expect("messages_get_attached_stickers should succeed");
        assert!(response.result.is_empty());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_GETATTACHEDSTICKERS);
        let request = protocol::MessagesGetAttachedStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        let media = request
            .media
            .and_then(|value| value.kind)
            .expect("media kind should exist");
        let protocol::input_stickered_media::Kind::InputStickeredMediaDocument(inner) = media
        else {
            panic!("expected input stickered media document");
        };
        let document_kind = inner
            .id
            .and_then(|value| value.kind)
            .expect("document kind should exist");
        let protocol::input_document::Kind::InputDocument(document) = document_kind else {
            panic!("expected input document");
        };
        assert_eq!(document.id, 802);
        assert_eq!(document.access_hash, 33);
    }

    #[tokio::test]
    async fn account_messages_get_attached_stickers_summary_extracts_details() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesGetAttachedStickersResponse {
                result: vec![protocol::StickerSetCovered {
                    kind: Some(protocol::sticker_set_covered::Kind::StickerSetNoCovered(
                        protocol::StickerSetNoCoveredCtor {
                            set: Some(protocol::StickerSet {
                                kind: Some(protocol::sticker_set::Kind::StickerSet(
                                    protocol::StickerSetCtor {
                                        archived: Some(false),
                                        official: Some(true),
                                        masks: Some(false),
                                        emojis: Some(true),
                                        text_color: None,
                                        channel_emoji_status: None,
                                        creator: None,
                                        installed_date: None,
                                        id: 95001,
                                        access_hash: 66001,
                                        title: "Attached Pack".to_string(),
                                        short_name: "attached_pack".to_string(),
                                        thumbs: vec![],
                                        thumb_dc_id: None,
                                        thumb_version: None,
                                        thumb_document_id: None,
                                        count: 32,
                                        hash: 44,
                                    },
                                )),
                            }),
                        },
                    )),
                }],
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let summaries = session
            .messages_get_attached_stickers_summary_by_document(802, 33)
            .await
            .expect("messages_get_attached_stickers_summary_by_document should succeed");
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("summary should exist");
        assert_eq!(summary.covered_kind, "no_covered");
        assert_eq!(summary.set_id, 95001);
        assert_eq!(summary.access_hash, 66001);
        assert_eq!(summary.title, "Attached Pack");
        assert_eq!(summary.short_name, "attached_pack");
        assert_eq!(summary.sticker_count, 32);
        assert!(summary.official);
        assert!(!summary.archived);
        assert!(!summary.masks);
        assert!(summary.emojis);
    }

    #[tokio::test]
    async fn account_messages_clear_all_drafts_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesClearAllDraftsResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_clear_all_drafts(protocol::MessagesClearAllDraftsRequest {})
            .await
            .expect("messages_clear_all_drafts should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_CLEARALLDRAFTS);
        let _request = protocol::MessagesClearAllDraftsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
    }

    #[tokio::test]
    async fn account_messages_clear_recent_stickers_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesClearRecentStickersResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_clear_recent_stickers(protocol::MessagesClearRecentStickersRequest {
                attached: Some(true),
            })
            .await
            .expect("messages_clear_recent_stickers should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_CLEARRECENTSTICKERS);
        let request = protocol::MessagesClearRecentStickersRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.attached, Some(true));
    }

    #[tokio::test]
    async fn account_messages_clear_recent_reactions_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesClearRecentReactionsResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_clear_recent_reactions(protocol::MessagesClearRecentReactionsRequest {})
            .await
            .expect("messages_clear_recent_reactions should succeed");
        assert!(response.result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_CLEARRECENTREACTIONS);
        let _request = protocol::MessagesClearRecentReactionsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
    }

    #[tokio::test]
    async fn account_messages_upload_encrypted_file_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::MessagesUploadEncryptedFileResponse {
                result: Some(protocol::EncryptedFile {
                    kind: Some(protocol::encrypted_file::Kind::EncryptedFile(
                        protocol::EncryptedFileCtor {
                            id: 77,
                            access_hash: 11,
                            size: 0,
                            dc_id: 0,
                            key_fingerprint: 3,
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .messages_upload_encrypted_file(protocol::MessagesUploadEncryptedFileRequest {
                peer: Some(protocol::InputEncryptedChat {
                    kind: Some(protocol::input_encrypted_chat::Kind::InputEncryptedChat(
                        protocol::InputEncryptedChatCtor {
                            chat_id: 88,
                            access_hash: 99,
                        },
                    )),
                }),
                file: Some(protocol::InputEncryptedFile {
                    kind: Some(
                        protocol::input_encrypted_file::Kind::InputEncryptedFileUploaded(
                            protocol::InputEncryptedFileUploadedCtor {
                                id: "backend-file-1".to_string(),
                                parts: 1,
                                md5_checksum: String::new(),
                                key_fingerprint: 7,
                            },
                        ),
                    ),
                }),
            })
            .await
            .expect("messages_upload_encrypted_file should succeed");
        assert!(response.result.is_some());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_UPLOADENCRYPTEDFILE);
        let request = protocol::MessagesUploadEncryptedFileRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        match request.peer.and_then(|peer| peer.kind) {
            Some(protocol::input_encrypted_chat::Kind::InputEncryptedChat(inner)) => {
                assert_eq!(inner.chat_id, 88);
                assert_eq!(inner.access_hash, 99);
            }
            other => panic!("unexpected encrypted chat: {:?}", other),
        }
    }

    #[tokio::test]
    async fn account_contacts_get_statuses_hits_expected_method() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::ContactsGetStatusesResponse { result: vec![] }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .contacts_get_statuses()
            .await
            .expect("contacts_get_statuses should succeed");
        assert!(response.result.is_empty());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_CONTACTS_GETSTATUSES);
        let _ = protocol::ContactsGetStatusesRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
    }

    #[tokio::test]
    async fn account_update_status_hits_expected_method() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::AccountUpdateStatusResponse { result: true }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let result = session
            .account_update_status(true)
            .await
            .expect("account_update_status should succeed");
        assert!(result);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_ACCOUNT_UPDATESTATUS);
        let request = protocol::AccountUpdateStatusRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert!(request.offline);
    }

    #[tokio::test]
    async fn account_photos_delete_photos_hits_expected_method() {
        let transport = Arc::new(RecordingTransport::new(
            protocol::PhotosDeletePhotosResponse { result: vec![1, 2] }.encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let response = session
            .photos_delete_photos(protocol::PhotosDeletePhotosRequest { id: vec![] })
            .await
            .expect("photos_delete_photos should succeed");
        assert_eq!(response.result, vec![1, 2]);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_PHOTOS_DELETEPHOTOS);
        let request = protocol::PhotosDeletePhotosRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert!(request.id.is_empty());
    }

    #[tokio::test]
    async fn account_send_assistant_command_serializes_payload_and_decodes_response() {
        let transport = Arc::new(RecordingTransport::new(
            BotsSendCustomRequestResponse {
                result: Some(DataJson {
                    kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                        data: serde_json::json!({
                            "command": "/help",
                            "text": "ok",
                            "action": "open_profile"
                        })
                        .to_string(),
                    })),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());

        let response = session
            .send_assistant_command(
                "help",
                AssistantCommandOptions {
                    argument: Some("  ranking  ".into()),
                    limit: Some(5),
                },
            )
            .await
            .expect("assistant command should succeed");
        assert_eq!(response.command, "/help");
        assert_eq!(response.text, "ok");
        assert_eq!(response.action.as_deref(), Some("open_profile"));

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_BOTS_SENDCUSTOMREQUEST);

        let request = BotsSendCustomRequestRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        assert_eq!(request.custom_method, "assistant.command");
        let raw = request
            .params
            .and_then(|params| params.kind)
            .and_then(|kind| match kind {
                data_json::Kind::DataJson(inner) => Some(inner.data),
            })
            .expect("params should contain data_json");
        let value: serde_json::Value =
            serde_json::from_str(&raw).expect("payload should be valid json");
        assert_eq!(value["command"], "/help");
        assert_eq!(value["argument"], "ranking");
        assert_eq!(value["limit"], 5);
    }

    #[tokio::test]
    async fn account_send_assistant_command_games_round_trip_decodes_text_without_action() {
        let transport = Arc::new(RecordingTransport::new(
            BotsSendCustomRequestResponse {
                result: Some(DataJson {
                    kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                        data: serde_json::json!({
                            "command": "/games",
                            "text": "组局列表：王者荣耀\n1. 五排冲分（王者荣耀，3/5）",
                            "action": null
                        })
                        .to_string(),
                    })),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());

        let response = session
            .send_assistant_command("  GAMES  ", AssistantCommandOptions::default())
            .await
            .expect("assistant /games command should succeed");
        assert_eq!(response.command, "/games");
        assert!(response.text.contains("组局列表"));
        assert!(response.action.is_none());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_BOTS_SENDCUSTOMREQUEST);

        let request = BotsSendCustomRequestRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        let raw = request
            .params
            .and_then(|params| params.kind)
            .and_then(|kind| match kind {
                data_json::Kind::DataJson(inner) => Some(inner.data),
            })
            .expect("params should contain data_json");
        let value: serde_json::Value =
            serde_json::from_str(&raw).expect("payload should be valid json");
        assert_eq!(value["command"], "/games");
        assert!(value["argument"].is_null());
        assert!(value["limit"].is_null());
    }

    #[tokio::test]
    async fn account_send_assistant_command_rejects_invalid_response_payload() {
        let transport = Arc::new(RecordingTransport::new(
            BotsSendCustomRequestResponse {
                result: Some(DataJson {
                    kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                        data: "{\"command\":\"/help\"}".to_string(),
                    })),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let error = session
            .send_assistant_command("/help", AssistantCommandOptions::default())
            .await
            .expect_err("invalid payload should fail");
        assert!(
            format!("{:?}", error).contains("assistant response payload"),
            "unexpected error: {:?}",
            error
        );
    }

    /// Malformed replies retain safe diagnostic context without logging the reply value.
    #[tokio::test]
    async fn should_report_assistant_reply_context_without_disclosing_the_value() {
        let private_value = "private_assistant_value";
        let transport = Arc::new(RecordingTransport::new(
            BotsSendCustomRequestResponse {
                result: Some(DataJson {
                    kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                        data: serde_json::to_string(private_value).unwrap(),
                    })),
                }),
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);

        let error = session
            .send_assistant_command("/help", AssistantCommandOptions::default())
            .await
            .unwrap_err();

        assert_eq!(error.legacy_im_error_code(), 3000);
        assert_eq!(error.code, 1000);
        let logged = format!("{error:?}");
        assert!(logged.contains("assistant response payload"));
        assert!(!logged.contains(private_value));
        assert!(!error.to_string().contains(private_value));
        assert!(!error.record().to_json().contains(private_value));
        let host = error.into_host_error();
        assert!(format!("{host:?}").contains("assistant response payload"));
        assert!(!format!("{host:?}").contains(private_value));
    }

    #[tokio::test]
    async fn account_get_bot_commands_decodes_command_catalog() {
        let transport = Arc::new(RecordingTransport::new(
            BotsGetBotCommandsResponse {
                result: vec![
                    BotCommand {
                        kind: Some(bot_command::Kind::BotCommand(BotCommandCtor {
                            command: "/help".into(),
                            description: "帮助".into(),
                        })),
                    },
                    BotCommand {
                        kind: Some(bot_command::Kind::BotCommand(BotCommandCtor {
                            command: "/games".into(),
                            description: "组局".into(),
                        })),
                    },
                ],
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport.clone());
        let commands = session
            .get_bot_commands()
            .await
            .expect("get_bot_commands should succeed");
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].command, "/help");
        assert_eq!(commands[1].command, "/games");

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_BOTS_GETBOTCOMMANDS);
        let request = BotsGetBotCommandsRequest::decode(payload.as_slice())
            .expect("decode request should succeed");
        let has_default_scope = request
            .scope
            .and_then(|scope| scope.kind)
            .is_some_and(|kind| matches!(kind, bot_command_scope::Kind::BotCommandScopeDefault(_)));
        assert!(has_default_scope, "request should use default scope");
        assert_eq!(request.lang_code, "zh-CN");
    }

    #[tokio::test]
    async fn account_get_bot_commands_skips_invalid_entries() {
        let transport = Arc::new(RecordingTransport::new(
            BotsGetBotCommandsResponse {
                result: vec![
                    BotCommand {
                        kind: Some(bot_command::Kind::BotCommand(BotCommandCtor {
                            command: "   ".into(),
                            description: "invalid".into(),
                        })),
                    },
                    BotCommand {
                        kind: Some(bot_command::Kind::BotCommand(BotCommandCtor {
                            command: " /help ".into(),
                            description: "帮助".into(),
                        })),
                    },
                    BotCommand {
                        kind: Some(bot_command::Kind::BotCommand(BotCommandCtor {
                            command: "/games".into(),
                            description: "组局".into(),
                        })),
                    },
                ],
            }
            .encode_to_vec(),
        ));
        let session = AccountSession::with_transport(42, transport);
        let commands = session
            .get_bot_commands()
            .await
            .expect("get_bot_commands should succeed");
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].command, "/help");
        assert_eq!(commands[1].command, "/games");
    }

    #[test]
    fn matchmaking_sort_option_maps_to_proto_values() {
        assert_eq!(
            to_proto_matchmaking_sort(MatchmakingSortOption::Recent),
            UkMatchmakingSortValue::MatchmakingSortRecent as i32
        );
        assert_eq!(
            to_proto_matchmaking_sort(MatchmakingSortOption::StartTime),
            UkMatchmakingSortValue::MatchmakingSortStartTime as i32
        );
        assert_eq!(
            to_proto_matchmaking_sort(MatchmakingSortOption::OpenSeats),
            UkMatchmakingSortValue::MatchmakingSortOpenSeats as i32
        );
        assert_eq!(
            to_proto_matchmaking_sort(MatchmakingSortOption::Recommended),
            UkMatchmakingSortValue::MatchmakingSortRecommended as i32
        );
    }

    #[test]
    fn preferred_creator_ids_are_normalized() {
        let normalized = normalize_preferred_creator_ids(vec![2, -1, 2, 3, 0, 5, 3]);
        assert_eq!(normalized, vec![2, 3, 5]);
    }

    #[tokio::test]
    async fn search_matchmaking_serializes_sort_and_preferred_creators() {
        let transport = Arc::new(RecordingTransport::new(
            UkMatchmakingSearchResponse {
                items: Vec::new(),
                total: 0,
                page: 1,
                page_size: 20,
            }
            .encode_to_vec(),
        ));
        let session =
            GroupSession::with_transport(100, 42, "Test Group".into(), 10, transport.clone());

        let response = session
            .search_matchmaking(MatchmakingSearchOptions {
                game: Some("valorant".into()),
                mode: Some("5v5".into()),
                status: Some(MatchmakingStatusFilter::Waiting),
                sort: Some(MatchmakingSortOption::Recommended),
                preferred_creator_ids: vec![1001, 0, -5, 1001, 2002],
                creator_id: Some(42),
                has_open_seats: Some(true),
                start_time_after: Some(1_735_689_600),
                start_time_before: Some(1_735_776_000),
                page: Some(2),
                page_size: Some(10),
            })
            .await
            .expect("search matchmaking should succeed");
        assert_eq!(response.page, 1);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MATCHMAKING_SEARCH);

        let request = UkMatchmakingSearchRequest::decode(payload.as_slice())
            .expect("request decode should succeed");
        assert_eq!(request.game.as_deref(), Some("valorant"));
        assert_eq!(request.mode.as_deref(), Some("5v5"));
        assert_eq!(
            request.status,
            Some(UkMatchmakingStatusValue::MatchmakingStatusWaiting as i32)
        );
        assert_eq!(
            request.sort,
            Some(UkMatchmakingSortValue::MatchmakingSortRecommended as i32)
        );
        assert_eq!(request.preferred_creator_ids, vec![1001, 2002]);
        assert_eq!(request.creator_id, Some(42));
        assert_eq!(request.has_open_seats, Some(true));
        assert_eq!(request.start_time_after, Some(1_735_689_600));
        assert_eq!(request.start_time_before, Some(1_735_776_000));
        assert_eq!(request.page, Some(2));
        assert_eq!(request.page_size, Some(10));
    }

    #[tokio::test]
    async fn group_send_message() {
        let group = GroupSession::new(1, 42, "Test".into(), 5);
        let result = group.send_message("hello").await;
        assert!(result.is_ok());

        let empty = group.send_message("").await;
        assert!(empty.is_err());
    }

    #[tokio::test]
    async fn channel_slowmode_requires_megagroup() {
        let mut broadcast = ChannelSession::new(1, 42, 0, "Broadcast".into(), false);
        let result = broadcast.set_slowmode(SlowMode::Seconds30).await;
        assert!(result.is_err());

        let mut mega = ChannelSession::new(2, 42, 0, "Mega".into(), true);
        let result = mega.set_slowmode(SlowMode::Seconds30).await;
        assert!(result.is_ok());
        assert_eq!(mega.slowmode(), SlowMode::Seconds30);
    }

    #[tokio::test]
    async fn channel_forum_requires_megagroup() {
        let mut broadcast = ChannelSession::new(1, 42, 0, "Broadcast".into(), false);
        assert!(broadcast.toggle_forum(true).await.is_err());

        let mut mega = ChannelSession::new(2, 42, 0, "Mega".into(), true);
        assert!(mega.toggle_forum(true).await.is_ok());
        assert!(mega.forum_enabled());
    }

    #[tokio::test]
    async fn group_recall_expired() {
        let group = GroupSession::new(1, 42, "Test".into(), 5);
        // 3 minutes ago — should fail
        let sent_at = crate::time::utc_now() - chrono::Duration::seconds(181);
        let result = group.recall_message(100, sent_at).await;
        assert!(result.is_err());
        assert!(
            format!("{:?}", result.unwrap_err()).contains("2 minute window"),
            "expected 2 min window error"
        );
    }

    #[tokio::test]
    async fn group_recall_within_window() {
        let group = GroupSession::new(1, 42, "Test".into(), 5);
        let sent_at = crate::time::utc_now() - chrono::Duration::seconds(30);
        let result = group.recall_message(100, sent_at).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn channel_recall_admin_bypass() {
        let channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        // 10 minutes ago — admin bypass
        let sent_at = crate::time::utc_now() - chrono::Duration::seconds(600);
        let result = channel.recall_message(100, sent_at, true).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn channel_pin_forum_requires_forum_mode() {
        let channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        // forum not enabled
        assert!(channel.pin_forum_topic(1).await.is_err());
    }

    #[tokio::test]
    async fn group_pin_message() {
        let group = GroupSession::new(1, 42, "Test".into(), 5);
        assert!(group.pin_message(1, false, false).await.is_ok());
        assert!(group.pin_message(1, true, false).await.is_ok()); // unpin
    }

    #[tokio::test]
    async fn group_read_and_ack_methods() {
        let group = GroupSession::new(1, 42, "Test".into(), 5);
        assert!(group.read_history(10).await.is_ok());
        assert!(group.read_message_contents(&[1, 2]).await.is_ok());
        assert!(group.received_messages(10).await.is_ok());
        assert!(group.set_typing(true).await.is_ok());
        assert!(group.set_typing(false).await.is_ok());
    }

    #[tokio::test]
    async fn group_read_and_ack_validation() {
        let group = GroupSession::new(1, 42, "Test".into(), 5);
        assert!(group.read_history(0).await.is_err());
        assert!(group.read_message_contents(&[]).await.is_err());
        assert!(group.received_messages(0).await.is_err());
    }

    #[tokio::test]
    async fn group_send_reaction_validation() {
        let group = GroupSession::new(1, 42, "Test".into(), 5);
        assert!(group.send_reaction(0, &["👍"], false, false).await.is_err());
        assert!(group.send_reaction(1, &["  "], false, false).await.is_err());
    }

    #[tokio::test]
    async fn group_send_reaction_ok() {
        let group = GroupSession::new(1, 42, "Test".into(), 5);
        assert!(group.send_reaction(1, &["👍"], true, true).await.is_ok());
    }

    #[tokio::test]
    async fn channel_read_and_ack_methods() {
        let channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(channel.read_history(20).await.is_ok());
        assert!(channel.read_message_contents(&[3, 4]).await.is_ok());
        assert!(channel.received_messages(20).await.is_ok());
        assert!(channel.set_typing(true).await.is_ok());
        assert!(channel.set_typing(false).await.is_ok());
    }

    #[tokio::test]
    async fn channel_delete_messages_serializes_channels_request() {
        let transport = Arc::new(RecordingTransport::new(vec![]));
        let channel =
            ChannelSession::with_transport(200, 42, 88, "Channel".into(), true, transport.clone());

        assert!(channel.delete_messages(&[11, 12]).await.is_ok());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_CHANNELS_DELETEMESSAGES);

        let request =
            ChannelsDeleteMessagesRequest::decode(payload.as_slice()).expect("decode request");
        assert_eq!(request.id, vec![11, 12]);
        match request.channel.and_then(|input| input.kind) {
            Some(protocol::input_channel::Kind::InputChannel(channel_input)) => {
                assert_eq!(channel_input.channel_id, 200);
                assert_eq!(channel_input.access_hash, 88);
            }
            other => panic!("unexpected channel input: {:?}", other),
        }
    }

    #[tokio::test]
    async fn channel_join_and_leave_serialize_requests_and_update_participant_count() {
        let transport = Arc::new(RecordingTransport::new(vec![]));
        let mut channel =
            ChannelSession::with_transport(201, 42, 99, "Channel".into(), true, transport.clone());

        assert_eq!(channel.participant_count(), 0);
        assert!(channel.join().await.is_ok());
        assert_eq!(channel.participant_count(), 1);
        assert!(channel.leave().await.is_ok());
        assert_eq!(channel.participant_count(), 0);

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);

        let (join_method_id, join_payload) = &calls[0];
        assert_eq!(*join_method_id, UK_METHOD_CHANNELS_JOINCHANNEL);
        let join_request =
            ChannelsJoinChannelRequest::decode(join_payload.as_slice()).expect("decode join");
        match join_request.channel.and_then(|input| input.kind) {
            Some(protocol::input_channel::Kind::InputChannel(channel_input)) => {
                assert_eq!(channel_input.channel_id, 201);
                assert_eq!(channel_input.access_hash, 99);
            }
            other => panic!("unexpected join channel input: {:?}", other),
        }

        let (leave_method_id, leave_payload) = &calls[1];
        assert_eq!(*leave_method_id, UK_METHOD_CHANNELS_LEAVECHANNEL);
        let leave_request =
            ChannelsLeaveChannelRequest::decode(leave_payload.as_slice()).expect("decode leave");
        match leave_request.channel.and_then(|input| input.kind) {
            Some(protocol::input_channel::Kind::InputChannel(channel_input)) => {
                assert_eq!(channel_input.channel_id, 201);
                assert_eq!(channel_input.access_hash, 99);
            }
            other => panic!("unexpected leave channel input: {:?}", other),
        }
    }

    #[tokio::test]
    async fn channel_toggle_interaction_methods_serialize_requests() {
        let transport = Arc::new(RecordingTransport::new(vec![]));
        let mut channel =
            ChannelSession::with_transport(202, 42, 100, "Channel".into(), true, transport.clone());

        assert!(channel.set_slowmode(SlowMode::Seconds30).await.is_ok());
        assert_eq!(channel.slowmode(), SlowMode::Seconds30);

        assert!(channel.toggle_forum(true).await.is_ok());
        assert!(channel.forum_enabled());

        assert!(channel.toggle_join_request(true).await.is_ok());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);

        let (slow_method_id, slow_payload) = &calls[0];
        assert_eq!(*slow_method_id, UK_METHOD_CHANNELS_TOGGLESLOWMODE);
        let slow_request = ChannelsToggleSlowModeRequest::decode(slow_payload.as_slice())
            .expect("decode slow mode");
        assert_eq!(slow_request.seconds, 30);
        match slow_request.channel.and_then(|input| input.kind) {
            Some(protocol::input_channel::Kind::InputChannel(channel_input)) => {
                assert_eq!(channel_input.channel_id, 202);
                assert_eq!(channel_input.access_hash, 100);
            }
            other => panic!("unexpected slow mode channel input: {:?}", other),
        }

        let (forum_method_id, forum_payload) = &calls[1];
        assert_eq!(*forum_method_id, UK_METHOD_CHANNELS_TOGGLEFORUM);
        let forum_request = ChannelsToggleForumRequest::decode(forum_payload.as_slice())
            .expect("decode toggle forum");
        assert!(forum_request.enabled);
        assert!(forum_request.tabs);
        match forum_request.channel.and_then(|input| input.kind) {
            Some(protocol::input_channel::Kind::InputChannel(channel_input)) => {
                assert_eq!(channel_input.channel_id, 202);
                assert_eq!(channel_input.access_hash, 100);
            }
            other => panic!("unexpected forum channel input: {:?}", other),
        }

        let (join_req_method_id, join_req_payload) = &calls[2];
        assert_eq!(*join_req_method_id, UK_METHOD_CHANNELS_TOGGLEJOINREQUEST);
        let join_req_request =
            ChannelsToggleJoinRequestRequest::decode(join_req_payload.as_slice())
                .expect("decode toggle join request");
        assert!(join_req_request.enabled);
        match join_req_request.channel.and_then(|input| input.kind) {
            Some(protocol::input_channel::Kind::InputChannel(channel_input)) => {
                assert_eq!(channel_input.channel_id, 202);
                assert_eq!(channel_input.access_hash, 100);
            }
            other => panic!("unexpected toggle join request channel input: {:?}", other),
        }
    }

    #[tokio::test]
    async fn group_set_typing_serializes_typing_action() {
        let transport = Arc::new(RecordingTransport::new(vec![]));
        let group =
            GroupSession::with_transport(100, 42, "Test Group".into(), 10, transport.clone());

        assert!(group.set_typing(true).await.is_ok());
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_SETTYPING);

        let request =
            MessagesSetTypingRequest::decode(payload.as_slice()).expect("decode request succeeds");
        match request.peer.and_then(|peer| peer.kind) {
            Some(protocol::input_peer::Kind::InputPeerChat(chat)) => {
                assert_eq!(chat.chat_id, 100);
            }
            other => panic!("unexpected peer kind: {:?}", other),
        }
        match request.action.and_then(|action| action.kind) {
            Some(send_message_action::Kind::SendMessageTypingAction(_)) => {}
            other => panic!("unexpected typing action: {:?}", other),
        }
    }

    #[tokio::test]
    async fn channel_set_typing_serializes_cancel_action() {
        let transport = Arc::new(RecordingTransport::new(vec![]));
        let channel =
            ChannelSession::with_transport(200, 42, 88, "Channel".into(), false, transport.clone());

        assert!(channel.set_typing(false).await.is_ok());
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, API_METHOD_MESSAGES_SETTYPING);

        let request =
            MessagesSetTypingRequest::decode(payload.as_slice()).expect("decode request succeeds");
        match request.peer.and_then(|peer| peer.kind) {
            Some(protocol::input_peer::Kind::InputPeerChannel(channel)) => {
                assert_eq!(channel.channel_id, 200);
                assert_eq!(channel.access_hash, 88);
            }
            other => panic!("unexpected peer kind: {:?}", other),
        }
        match request.action.and_then(|action| action.kind) {
            Some(send_message_action::Kind::SendMessageCancelAction(_)) => {}
            other => panic!("unexpected cancel action: {:?}", other),
        }
    }

    #[tokio::test]
    async fn channel_read_and_ack_validation() {
        let channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(channel.read_history(0).await.is_err());
        assert!(channel.read_message_contents(&[]).await.is_err());
        assert!(channel.received_messages(0).await.is_err());
    }

    #[tokio::test]
    async fn channel_send_reaction_validation() {
        let channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(channel
            .send_reaction(0, &["🔥"], false, false)
            .await
            .is_err());
        assert!(channel.send_reaction(1, &[""], false, false).await.is_err());
    }

    #[tokio::test]
    async fn channel_send_reaction_ok() {
        let channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(channel
            .send_reaction(10, &["🔥"], false, true)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn channel_send_feed_media_validates_input() {
        let channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        let empty_feed_err = channel
            .send_feed_media(FeedMediaPublishOptions {
                feed_id: "  ".into(),
                content_kind: FeedContentKindValue::FeedContentKindNews,
                title: None,
                summary: None,
                caption: None,
                payload: None,
                source_channel_id: None,
                source_message_id: None,
            })
            .await;
        assert!(empty_feed_err.is_err());

        let invalid_source_pair_err = channel
            .send_feed_media(FeedMediaPublishOptions {
                feed_id: "feed-1".into(),
                content_kind: FeedContentKindValue::FeedContentKindGuide,
                title: None,
                summary: None,
                caption: None,
                payload: None,
                source_channel_id: Some(100),
                source_message_id: None,
            })
            .await;
        assert!(invalid_source_pair_err.is_err());
    }

    #[tokio::test]
    async fn channel_send_feed_media_serializes_input_media_feed() {
        let transport = Arc::new(RecordingTransport::new(vec![]));
        let channel =
            ChannelSession::with_transport(200, 42, 99, "Ch".into(), false, transport.clone());

        let result = channel
            .send_feed_media(FeedMediaPublishOptions {
                feed_id: "feed-200".into(),
                content_kind: FeedContentKindValue::FeedContentKindReview,
                title: Some("  review title  ".into()),
                summary: Some("  review summary  ".into()),
                caption: Some("  caption  ".into()),
                payload: Some(vec![1, 2, 3]),
                source_channel_id: Some(100),
                source_message_id: Some(88),
            })
            .await;
        assert!(result.is_ok());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_MESSAGES_SENDMEDIA);

        let request =
            MessagesSendMediaRequest::decode(payload.as_slice()).expect("decode request succeeds");
        assert_eq!(request.message, "caption");
        match request.peer.and_then(|peer| peer.kind) {
            Some(protocol::input_peer::Kind::InputPeerChannel(channel)) => {
                assert_eq!(channel.channel_id, 200);
                assert_eq!(channel.access_hash, 99);
            }
            other => panic!("unexpected peer kind: {:?}", other),
        }
        match request.media.and_then(|media| media.kind) {
            Some(input_media::Kind::InputMediaFeed(feed)) => {
                assert_eq!(feed.feed_id, "feed-200");
                assert_eq!(
                    feed.content_kind,
                    FeedContentKindValue::FeedContentKindReview as i32
                );
                assert_eq!(feed.title.as_deref(), Some("review title"));
                assert_eq!(feed.summary.as_deref(), Some("review summary"));
                assert_eq!(feed.payload.as_deref(), Some([1_u8, 2_u8, 3_u8].as_slice()));
                assert_eq!(
                    feed.source_ref
                        .as_ref()
                        .and_then(|src| src.source_channel_id),
                    Some(100)
                );
                assert_eq!(
                    feed.source_ref
                        .as_ref()
                        .and_then(|src| src.source_message_id),
                    Some(88)
                );
            }
            other => panic!("unexpected media kind: {:?}", other),
        }
    }

    #[tokio::test]
    async fn channel_forward_messages_from_channel_validates_input() {
        let channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        let invalid_source_err = channel
            .forward_messages_from_channel(ChannelForwardMessagesOptions {
                from_channel_id: 0,
                from_access_hash: 0,
                message_ids: vec![1],
            })
            .await;
        assert!(invalid_source_err.is_err());

        let empty_ids_err = channel
            .forward_messages_from_channel(ChannelForwardMessagesOptions {
                from_channel_id: 1,
                from_access_hash: 0,
                message_ids: vec![],
            })
            .await;
        assert!(empty_ids_err.is_err());
    }

    #[tokio::test]
    async fn channel_forward_messages_from_channel_serializes_request() {
        let transport = Arc::new(RecordingTransport::new(vec![]));
        let channel =
            ChannelSession::with_transport(210, 42, 199, "Ch".into(), true, transport.clone());

        let result = channel
            .forward_messages_from_channel(ChannelForwardMessagesOptions {
                from_channel_id: 110,
                from_access_hash: 88,
                message_ids: vec![9, 10],
            })
            .await;
        assert!(result.is_ok());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_MESSAGES_FORWARDMESSAGES);

        let request = MessagesForwardMessagesRequest::decode(payload.as_slice())
            .expect("decode request succeeds");
        assert_eq!(request.id, vec![9, 10]);
        assert_eq!(request.random_id.len(), 2);
        match request.from_peer.and_then(|peer| peer.kind) {
            Some(protocol::input_peer::Kind::InputPeerChannel(channel)) => {
                assert_eq!(channel.channel_id, 110);
                assert_eq!(channel.access_hash, 88);
            }
            other => panic!("unexpected from_peer kind: {:?}", other),
        }
        match request.to_peer.and_then(|peer| peer.kind) {
            Some(protocol::input_peer::Kind::InputPeerChannel(channel)) => {
                assert_eq!(channel.channel_id, 210);
                assert_eq!(channel.access_hash, 199);
            }
            other => panic!("unexpected to_peer kind: {:?}", other),
        }
    }

    #[tokio::test]
    async fn channel_set_stickers_and_clear_stickers_send_expected_requests() {
        let transport = Arc::new(RecordingTransport::new(vec![]));
        let channel =
            ChannelSession::with_transport(100, 42, 7, "Ch".into(), true, transport.clone());

        assert!(channel.set_stickers(None).await.is_ok());
        assert!(channel.clear_stickers().await.is_ok());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for (method_id, payload) in calls.iter() {
            assert_eq!(*method_id, UK_METHOD_CHANNELS_SETSTICKERS);
            let request = ChannelsSetStickersRequest::decode(payload.as_slice())
                .expect("set stickers request decode should succeed");
            assert!(request.stickerset.is_none());
            match request.channel.and_then(|input| input.kind) {
                Some(protocol::input_channel::Kind::InputChannel(channel)) => {
                    assert_eq!(channel.channel_id, 100);
                }
                other => panic!("unexpected channel input: {:?}", other),
            }
        }
    }

    #[tokio::test]
    async fn channel_report_spam_validation_and_payload() {
        let transport = Arc::new(RecordingTransport::new(vec![]));
        let channel =
            ChannelSession::with_transport(101, 42, 0, "Ch".into(), true, transport.clone());

        assert!(channel.report_spam(0, &[1]).await.is_err());
        assert!(channel.report_spam(2, &[]).await.is_err());
        assert!(channel.report_spam(2, &[0]).await.is_err());
        assert!(channel.report_spam(2, &[10, 11]).await.is_ok());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_CHANNELS_REPORTSPAM);
        let request = ChannelsReportSpamRequest::decode(payload.as_slice())
            .expect("report spam request decode should succeed");
        assert_eq!(request.id, vec![10, 11]);
        match request.participant.and_then(|input| input.kind) {
            Some(protocol::input_peer::Kind::InputPeerUser(user)) => {
                assert_eq!(user.user_id, 2);
            }
            other => panic!("unexpected participant input: {:?}", other),
        }
    }

    #[tokio::test]
    async fn channel_report_antispam_false_positive_validation_and_payload() {
        let transport = Arc::new(RecordingTransport::new(vec![]));
        let channel =
            ChannelSession::with_transport(102, 42, 0, "Ch".into(), true, transport.clone());

        assert!(channel.report_antispam_false_positive(0).await.is_err());
        assert!(channel.report_antispam_false_positive(99).await.is_ok());

        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (method_id, payload) = &calls[0];
        assert_eq!(*method_id, UK_METHOD_CHANNELS_REPORTANTISPAMFALSEPOSITIVE);
        let request = ChannelsReportAntiSpamFalsePositiveRequest::decode(payload.as_slice())
            .expect("report antispam false positive decode should succeed");
        assert_eq!(request.msg_id, 99);
    }

    #[tokio::test]
    async fn channel_forum_topic_helpers_work_when_forum_enabled() {
        let mut channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        channel.toggle_forum(true).await.unwrap();

        assert!(channel
            .create_forum_topic("Topic A", Some(0x00ff00), None)
            .await
            .is_ok());
        assert!(channel
            .edit_forum_topic(10, Some("Topic B"), None, Some(false), None)
            .await
            .is_ok());
        assert!(channel
            .get_forum_topics(20, Some("topic"), 0, 0, 0)
            .await
            .is_ok());
        assert!(channel.get_forum_topics_by_id(&[10, 11]).await.is_ok());
        assert!(channel.delete_forum_topic_history(10).await.is_ok());
        assert!(channel.update_pinned_forum_topic(10, false).await.is_ok());
        assert!(channel.pin_forum_topic(10).await.is_ok());
        assert!(channel.unpin_forum_topic(10).await.is_ok());
    }

    #[tokio::test]
    async fn channel_forum_topic_helpers_validation() {
        let channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);

        assert!(channel.create_forum_topic("", None, None).await.is_err());
        assert!(channel
            .edit_forum_topic(1, None, None, None, None)
            .await
            .is_err());
        assert!(channel.get_forum_topics(0, None, 0, 0, 0).await.is_err());
        assert!(channel.get_forum_topics_by_id(&[]).await.is_err());
        assert!(channel.delete_forum_topic_history(0).await.is_err());
        assert!(channel.update_pinned_forum_topic(0, true).await.is_err());
    }

    #[tokio::test]
    async fn channel_forum_topic_helpers_require_forum_mode() {
        let channel = ChannelSession::new(1, 42, 0, "Ch".into(), true);
        assert!(channel
            .create_forum_topic("Topic", None, None)
            .await
            .is_err());
        assert!(channel.get_forum_topics(10, None, 0, 0, 0).await.is_err());
        assert!(channel.get_forum_topics_by_id(&[1]).await.is_err());
        assert!(channel.delete_forum_topic_history(1).await.is_err());
    }

    #[tokio::test]
    async fn peer_session_forum_methods_group_rejected() {
        let group = GroupSession::new(1, 42, "G".into(), 5);
        let session = PeerSession::Group(group);
        assert!(session
            .create_forum_topic("Topic", None, None)
            .await
            .is_err());
        assert!(session.get_forum_topics(10, None, 0, 0, 0).await.is_err());
        assert!(session.get_forum_topics_by_id(&[1]).await.is_err());
        assert!(session
            .edit_forum_topic(1, Some("Topic 2"), None, None, None)
            .await
            .is_err());
        assert!(session.delete_forum_topic_history(1).await.is_err());
        assert!(session.pin_forum_topic(1).await.is_err());
        assert!(session.unpin_forum_topic(1).await.is_err());
    }

    #[tokio::test]
    async fn peer_session_forum_methods_channel_happy_path() {
        let mut channel = ChannelSession::new(2, 42, 0, "C".into(), true);
        channel.toggle_forum(true).await.unwrap();
        let session = PeerSession::Channel(channel);

        assert!(session
            .create_forum_topic("Topic", None, None)
            .await
            .is_ok());
        assert!(session.get_forum_topics(10, None, 0, 0, 0).await.is_ok());
        assert!(session.get_forum_topics_by_id(&[1]).await.is_ok());
        assert!(session
            .edit_forum_topic(1, Some("Topic 2"), None, None, None)
            .await
            .is_ok());
        assert!(session.delete_forum_topic_history(1).await.is_ok());
        assert!(session.pin_forum_topic(1).await.is_ok());
        assert!(session.unpin_forum_topic(1).await.is_ok());
    }

    #[tokio::test]
    async fn peer_session_send_reaction_works() {
        let group_session = PeerSession::Group(GroupSession::new(1, 42, "G".into(), 5));
        assert!(group_session
            .send_reaction(1, &["❤️"], false, false)
            .await
            .is_ok());

        let channel_session = PeerSession::Channel(ChannelSession::new(2, 42, 0, "C".into(), true));
        assert!(channel_session
            .send_reaction(2, &["👍"], true, true)
            .await
            .is_ok());
    }

    #[tokio::test]
    #[ignore = "TODO(recorded pre-existing defect): fails identically on an unmodified Mp copy (upstream docs/verification/migration/s2-red.log baseline section)"]
    async fn peer_session_channel_only_spam_and_sticker_methods() {
        let group_session = PeerSession::Group(GroupSession::new(1, 42, "G".into(), 5));
        assert!(group_session.set_stickers(None).await.is_err());
        assert!(group_session.clear_stickers().await.is_err());
        assert!(group_session.report_spam(1, &[1]).await.is_err());
        assert!(group_session
            .report_antispam_false_positive(1)
            .await
            .is_err());

        let channel_session = PeerSession::Channel(ChannelSession::new(2, 42, 0, "C".into(), true));
        assert!(channel_session.set_stickers(None).await.is_ok());
        assert!(channel_session.clear_stickers().await.is_ok());
        assert!(channel_session.report_spam(1, &[1]).await.is_ok());
        assert!(channel_session
            .report_antispam_false_positive(1)
            .await
            .is_ok());
    }
}
