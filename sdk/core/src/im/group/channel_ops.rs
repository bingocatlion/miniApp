/// 频道/超大群会话（映射 channels.* UK 方法）
///
/// 用于 >200 人的读扩散模型，包括:
/// - 广播频道 (broadcast)
/// - 超级群 (megagroup)
/// - 论坛模式 (forum)
pub struct ChannelSession {
    /// 频道 ID
    channel_id: i64,
    /// 当前用户 ID
    #[allow(dead_code)]
    user_id: i64,
    /// 租户/应用隔离 ID（0 表示未指定）
    app_id: i64,
    /// 访问哈希
    access_hash: i64,
    /// 频道标题（本地缓存）
    title: String,
    /// 是否为超级群
    is_megagroup: bool,
    /// 是否启用论坛
    forum_enabled: bool,
    /// 慢速模式
    slowmode: SlowMode,
    /// 成员数（本地缓存）
    participant_count: i32,
    /// 会话 RPC 传输
    rpc_transport: Arc<dyn SessionRpcTransport>,
}

impl ChannelSession {
    pub fn new(
        channel_id: i64,
        user_id: i64,
        access_hash: i64,
        title: String,
        is_megagroup: bool,
    ) -> Self {
        Self::new_with_app_id(channel_id, user_id, 0, access_hash, title, is_megagroup)
    }

    pub fn new_with_app_id(
        channel_id: i64,
        user_id: i64,
        app_id: i64,
        access_hash: i64,
        title: String,
        is_megagroup: bool,
    ) -> Self {
        Self::with_transport_with_app_id(
            channel_id,
            user_id,
            app_id,
            access_hash,
            title,
            is_megagroup,
            Arc::new(LocalRequestIdTransport),
        )
    }

    pub fn with_transport(
        channel_id: i64,
        user_id: i64,
        access_hash: i64,
        title: String,
        is_megagroup: bool,
        rpc_transport: Arc<dyn SessionRpcTransport>,
    ) -> Self {
        Self::with_transport_with_app_id(
            channel_id,
            user_id,
            0,
            access_hash,
            title,
            is_megagroup,
            rpc_transport,
        )
    }

    pub fn with_transport_with_app_id(
        channel_id: i64,
        user_id: i64,
        app_id: i64,
        access_hash: i64,
        title: String,
        is_megagroup: bool,
        rpc_transport: Arc<dyn SessionRpcTransport>,
    ) -> Self {
        Self {
            channel_id,
            user_id,
            app_id,
            access_hash,
            title,
            is_megagroup,
            forum_enabled: false,
            slowmode: SlowMode::Off,
            participant_count: 0,
            rpc_transport,
        }
    }

    pub fn from_runtime(
        channel_id: i64,
        user_id: i64,
        access_hash: i64,
        title: String,
        is_megagroup: bool,
        runtime: &ProtocolClientRuntime,
    ) -> Self {
        Self::from_runtime_with_app_id(
            channel_id,
            user_id,
            0,
            access_hash,
            title,
            is_megagroup,
            runtime,
        )
    }

    pub fn from_runtime_with_app_id(
        channel_id: i64,
        user_id: i64,
        app_id: i64,
        access_hash: i64,
        title: String,
        is_megagroup: bool,
        runtime: &ProtocolClientRuntime,
    ) -> Self {
        Self::with_transport_with_app_id(
            channel_id,
            user_id,
            app_id,
            access_hash,
            title,
            is_megagroup,
            Arc::new(ProtocolClientRpcTransport::from_runtime(runtime)),
        )
    }

    async fn send_uk_request<T: Message>(&self, method_id: i32, request: T) -> Result<i64> {
        self.rpc_transport
            .call(method_id, request.encode_to_vec())
            .await
    }

    async fn send_uk_request_with_response<T: Message, R: Message + Default>(
        &self,
        method_id: i32,
        request: T,
    ) -> Result<R> {
        let bytes = self
            .rpc_transport
            .call_with_response(method_id, request.encode_to_vec())
            .await?;

        R::decode(bytes.as_slice()).map_err(|err| {
            SdkError::Serialization(format!(
                "failed to decode rpc response (method_id={}): {}",
                method_id, err
            ))
        })
    }

    pub fn channel_id(&self) -> i64 {
        self.channel_id
    }

    pub fn app_id(&self) -> i64 {
        self.app_id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn is_megagroup(&self) -> bool {
        self.is_megagroup
    }

    pub fn forum_enabled(&self) -> bool {
        self.forum_enabled
    }

    pub fn slowmode(&self) -> SlowMode {
        self.slowmode
    }

    pub fn participant_count(&self) -> i32 {
        self.participant_count
    }

    /// 发送消息（仅超级群 / 频道管理员可用）
    ///
    /// 映射: `messages.sendMessage` (peer = inputPeerChannel)
    pub async fn send_message(&self, content: &str) -> Result<i64> {
        if content.is_empty() {
            return Err(SdkError::InternalError(
                "message content cannot be empty".into(),
            ));
        }

        debug!(channel_id = self.channel_id, "sending message to channel");

        let request = MessagesSendMessageRequest {
            no_webpage: None,
            silent: None,
            background: None,
            clear_draft: None,
            noforwards: None,
            update_stickersets_order: None,
            invert_media: None,
            allow_paid_floodskip: None,
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            reply_to: None,
            message: content.to_string(),
            random_id: next_random_id(),
            reply_markup: None,
            entities: Vec::new(),
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_SENDMESSAGE, request)
            .await
    }

    /// 发送 Feed 媒体消息（频道）
    ///
    /// 映射: `messages.sendMedia` (media = `inputMediaFeed`)
    /// 后端会自动将消息与 feed 绑定到 `feed_message_refs`。
    pub async fn send_feed_media(&self, options: FeedMediaPublishOptions) -> Result<i64> {
        let options = options.normalize()?;
        let source_ref = match (options.source_channel_id, options.source_message_id) {
            (Some(source_channel_id), Some(source_message_id)) => Some(FeedSourceRef {
                source_channel_id: Some(source_channel_id),
                source_message_id: Some(source_message_id),
            }),
            _ => None,
        };

        let request = MessagesSendMediaRequest {
            silent: None,
            background: None,
            clear_draft: None,
            noforwards: None,
            update_stickersets_order: None,
            invert_media: None,
            allow_paid_floodskip: None,
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            reply_to: None,
            media: Some(InputMedia {
                kind: Some(input_media::Kind::InputMediaFeed(InputMediaFeedCtor {
                    feed_id: options.feed_id,
                    content_kind: options.content_kind as i32,
                    title: options.title,
                    summary: options.summary,
                    source_ref,
                    payload: options.payload,
                })),
            }),
            message: options.caption.unwrap_or_default(),
            random_id: next_random_id(),
            reply_markup: None,
            entities: Vec::new(),
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_SENDMEDIA, request)
            .await
    }

    /// 从源频道转发消息到当前频道。
    ///
    /// 映射: `messages.forwardMessages`
    /// 若源消息为 Feed 媒体且已有绑定，后端会自动复制 feed 引用。
    pub async fn forward_messages_from_channel(
        &self,
        options: ChannelForwardMessagesOptions,
    ) -> Result<i64> {
        if options.from_channel_id <= 0 {
            return Err(SdkError::InternalError(
                "from_channel_id must be positive".into(),
            ));
        }
        if options.message_ids.is_empty() {
            return Err(SdkError::InternalError(
                "message_ids cannot be empty".into(),
            ));
        }
        if options.message_ids.iter().any(|value| *value <= 0) {
            return Err(SdkError::InternalError(
                "message_ids must be positive".into(),
            ));
        }
        let ids = checked_i32_vec(&options.message_ids, "message_id")?;
        let random_id = (0..ids.len()).map(|_| next_random_id()).collect();

        let request = MessagesForwardMessagesRequest {
            silent: None,
            background: None,
            with_my_score: None,
            drop_author: None,
            drop_media_captions: None,
            noforwards: None,
            allow_paid_floodskip: None,
            from_peer: Some(input_peer_channel_with_app_id(
                options.from_channel_id,
                options.from_access_hash,
                self.app_id,
            )),
            id: ids,
            random_id,
            to_peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            top_msg_id: None,
            reply_to: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            video_timestamp: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_FORWARDMESSAGES, request)
            .await
    }

    /// 加入频道
    ///
    /// 映射: `channels.joinChannel`
    pub async fn join(&mut self) -> Result<()> {
        info!(channel_id = self.channel_id, "joining channel");
        let request = ChannelsJoinChannelRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
        };
        self.send_uk_request(UK_METHOD_CHANNELS_JOINCHANNEL, request)
            .await?;
        self.participant_count += 1;
        Ok(())
    }

    /// 离开频道
    ///
    /// 映射: `channels.leaveChannel`
    pub async fn leave(&mut self) -> Result<()> {
        info!(channel_id = self.channel_id, "leaving channel");
        let request = ChannelsLeaveChannelRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
        };
        self.send_uk_request(UK_METHOD_CHANNELS_LEAVECHANNEL, request)
            .await?;
        self.participant_count = (self.participant_count - 1).max(0);
        Ok(())
    }

    /// 编辑频道标题
    ///
    /// 映射: `channels.editTitle`
    pub async fn edit_title(&mut self, new_title: &str) -> Result<()> {
        if new_title.trim().is_empty() {
            return Err(SdkError::InternalError("title cannot be empty".into()));
        }

        debug!(
            channel_id = self.channel_id,
            new_title, "editing channel title"
        );
        let request = ChannelsEditTitleRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            title: new_title.to_string(),
        };
        self.send_uk_request(UK_METHOD_CHANNELS_EDITTITLE, request)
            .await?;
        self.title = new_title.to_string();
        Ok(())
    }

    /// 邀请用户加入频道
    ///
    /// 映射: `channels.inviteToChannel`
    pub async fn invite_users(&mut self, user_ids: &[i64]) -> Result<()> {
        if user_ids.is_empty() {
            return Err(SdkError::InternalError("no users to invite".into()));
        }

        debug!(
            channel_id = self.channel_id,
            count = user_ids.len(),
            "inviting users to channel"
        );
        let users = user_ids.iter().copied().map(input_user).collect();
        let request = ChannelsInviteToChannelRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            users,
        };
        self.send_uk_request(UK_METHOD_CHANNELS_INVITETOCHANNEL, request)
            .await?;
        self.participant_count += user_ids.len() as i32;
        Ok(())
    }

    /// 设置管理员
    ///
    /// 映射: `channels.editAdmin`
    pub async fn set_admin(
        &self,
        target_user_id: i64,
        rights: ChatAdminRights,
        rank: &str,
    ) -> Result<()> {
        debug!(
            channel_id = self.channel_id,
            target_user_id, "setting admin"
        );
        let request = ChannelsEditAdminRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            user_id: Some(input_user(target_user_id)),
            admin_rights: Some(to_uk_admin_rights(rights)),
            rank: rank.to_string(),
        };
        self.send_uk_request(UK_METHOD_CHANNELS_EDITADMIN, request)
            .await?;
        Ok(())
    }

    /// 封禁/解封用户
    ///
    /// 映射: `channels.editBanned`
    pub async fn ban_user(&self, target_user_id: i64, banned: bool) -> Result<()> {
        debug!(
            channel_id = self.channel_id,
            target_user_id, banned, "banning/unbanning user"
        );
        let request = ChannelsEditBannedRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            participant: Some(input_peer_user_with_app_id(target_user_id, self.app_id)),
            banned_rights: Some(to_uk_banned_rights(banned)),
        };
        self.send_uk_request(UK_METHOD_CHANNELS_EDITBANNED, request)
            .await?;
        Ok(())
    }

    /// 设置慢速模式
    ///
    /// 映射: `channels.toggleSlowMode`
    pub async fn set_slowmode(&mut self, mode: SlowMode) -> Result<()> {
        if !self.is_megagroup {
            return Err(SdkError::InternalError(
                "slowmode is only available for megagroups".into(),
            ));
        }

        debug!(
            channel_id = self.channel_id,
            seconds = mode.to_seconds(),
            "setting slowmode"
        );
        let request = ChannelsToggleSlowModeRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            seconds: mode.to_seconds(),
        };
        self.send_uk_request(UK_METHOD_CHANNELS_TOGGLESLOWMODE, request)
            .await?;
        self.slowmode = mode;
        Ok(())
    }

    /// 切换论坛模式
    ///
    /// 映射: `channels.toggleForum`
    pub async fn toggle_forum(&mut self, enabled: bool) -> Result<()> {
        if !self.is_megagroup {
            return Err(SdkError::InternalError(
                "forum mode is only available for megagroups".into(),
            ));
        }

        debug!(channel_id = self.channel_id, enabled, "toggling forum mode");
        let request = ChannelsToggleForumRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            enabled,
            tabs: enabled,
        };
        self.send_uk_request(UK_METHOD_CHANNELS_TOGGLEFORUM, request)
            .await?;
        self.forum_enabled = enabled;
        Ok(())
    }

    /// 绑定/清空频道贴纸包
    ///
    /// 映射: `channels.setStickers`
    /// - `stickerset = Some(...)` 绑定指定贴纸包
    /// - `stickerset = None` 清空当前频道贴纸包
    pub async fn set_stickers(&self, stickerset: Option<protocol::InputStickerSet>) -> Result<()> {
        debug!(
            channel_id = self.channel_id,
            has_sticker_set = stickerset.is_some(),
            "setting channel sticker set"
        );
        let request = ChannelsSetStickersRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            stickerset,
        };
        self.send_uk_request(UK_METHOD_CHANNELS_SETSTICKERS, request)
            .await?;
        Ok(())
    }

    /// 清空频道贴纸包
    pub async fn clear_stickers(&self) -> Result<()> {
        self.set_stickers(None).await
    }

    /// 举报频道内垃圾消息/用户
    ///
    /// 映射: `channels.reportSpam`
    pub async fn report_spam(&self, target_user_id: i64, message_ids: &[i64]) -> Result<()> {
        if target_user_id <= 0 {
            return Err(SdkError::InternalError(
                "target_user_id must be positive".into(),
            ));
        }
        if message_ids.is_empty() {
            return Err(SdkError::InternalError(
                "message_ids cannot be empty".into(),
            ));
        }
        if message_ids.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "all message_ids must be positive".into(),
            ));
        }

        debug!(
            channel_id = self.channel_id,
            target_user_id,
            message_count = message_ids.len(),
            "reporting spam in channel"
        );
        let request = ChannelsReportSpamRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            participant: Some(input_peer_user_with_app_id(target_user_id, self.app_id)),
            id: checked_i32_vec(message_ids, "message_id")?,
        };
        let _: ChannelsReportSpamResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_REPORTSPAM, request)
            .await?;
        Ok(())
    }

    /// 反馈反垃圾误判
    ///
    /// 映射: `channels.reportAntiSpamFalsePositive`
    pub async fn report_antispam_false_positive(&self, msg_id: i64) -> Result<()> {
        if msg_id <= 0 {
            return Err(SdkError::InternalError("msg_id must be positive".into()));
        }

        debug!(
            channel_id = self.channel_id,
            msg_id, "reporting antispam false positive"
        );
        let request = ChannelsReportAntiSpamFalsePositiveRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            msg_id: checked_i32(msg_id, "msg_id")?,
        };
        let _: ChannelsReportAntiSpamFalsePositiveResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_REPORTANTISPAMFALSEPOSITIVE, request)
            .await?;
        Ok(())
    }

    /// 切换加入审核
    ///
    /// 映射: `channels.toggleJoinRequest`
    pub async fn toggle_join_request(&self, enabled: bool) -> Result<()> {
        debug!(
            channel_id = self.channel_id,
            enabled, "toggling join request"
        );
        let request = ChannelsToggleJoinRequestRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            enabled,
        };
        self.send_uk_request(UK_METHOD_CHANNELS_TOGGLEJOINREQUEST, request)
            .await?;
        Ok(())
    }

    /// 删除频道
    ///
    /// 映射: `channels.deleteChannel`
    pub async fn delete(&self) -> Result<()> {
        info!(channel_id = self.channel_id, "deleting channel");
        let request = ChannelsDeleteChannelRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
        };
        self.send_uk_request(UK_METHOD_CHANNELS_DELETECHANNEL, request)
            .await?;
        Ok(())
    }

    /// 编辑消息
    ///
    /// 映射: `messages.editMessage` (peer = inputPeerChannel)
    pub async fn edit_message(&self, message_id: i64, new_content: &str) -> Result<()> {
        if new_content.is_empty() {
            return Err(SdkError::InternalError(
                "edited content cannot be empty".into(),
            ));
        }
        debug!(
            channel_id = self.channel_id,
            message_id, "editing message in channel"
        );
        let request = MessagesEditMessageRequest {
            no_webpage: None,
            invert_media: None,
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            id: checked_i32(message_id, "message_id")?,
            message: Some(new_content.to_string()),
            media: None,
            reply_markup: None,
            entities: Vec::new(),
            schedule_date: None,
            schedule_repeat_period: None,
            quick_reply_shortcut_id: None,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_EDITMESSAGE, request)
            .await?;
        Ok(())
    }

    /// 删除频道消息
    ///
    /// 映射: `channels.deleteMessages` (method_id = -2067661490)
    pub async fn delete_messages(&self, message_ids: &[i64]) -> Result<()> {
        if message_ids.is_empty() {
            return Err(SdkError::InternalError("no messages to delete".into()));
        }
        debug!(
            channel_id = self.channel_id,
            count = message_ids.len(),
            "deleting messages in channel"
        );
        let request = ChannelsDeleteMessagesRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            id: checked_i32_vec(message_ids, "message_id")?,
        };
        self.send_uk_request(UK_METHOD_CHANNELS_DELETEMESSAGES, request)
            .await?;
        Ok(())
    }

    /// 撤回消息（2 分钟窗口，管理员不受此限制）
    ///
    /// 映射: `channels.deleteMessages`（客户端做时间预检）
    pub async fn recall_message(
        &self,
        message_id: i64,
        sent_at: chrono::DateTime<chrono::Utc>,
        is_admin: bool,
    ) -> Result<()> {
        if !is_admin {
            let elapsed = crate::time::utc_now().signed_duration_since(sent_at);
            if elapsed.num_seconds() > 120 {
                return Err(SdkError::InternalError(
                    "cannot recall message: 2 minute window has expired".into(),
                ));
            }
        }
        debug!(
            channel_id = self.channel_id,
            message_id, "recalling message"
        );
        self.delete_messages(&[message_id]).await
    }

    /// 置顶/取消置顶消息
    ///
    /// 映射: `messages.updatePinnedMessage` (peer = inputPeerChannel)
    pub async fn pin_message(&self, message_id: i64, unpin: bool, silent: bool) -> Result<()> {
        debug!(
            channel_id = self.channel_id,
            message_id, unpin, silent, "pin/unpin message in channel"
        );
        let request = MessagesUpdatePinnedMessageRequest {
            silent: silent.then_some(true),
            unpin: unpin.then_some(true),
            pm_oneside: None,
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            id: checked_i32(message_id, "message_id")?,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_UPDATEPINNEDMESSAGE, request)
            .await?;
        Ok(())
    }

    /// 更新置顶论坛话题
    ///
    /// 映射: `messages.updatePinnedForumTopic` (method_id = 392032849)
    pub async fn update_pinned_forum_topic(&self, topic_id: i64, pinned: bool) -> Result<()> {
        if !self.forum_enabled {
            return Err(SdkError::InternalError("forum mode is not enabled".into()));
        }
        if topic_id <= 0 {
            return Err(SdkError::InternalError("topic_id must be positive".into()));
        }
        debug!(
            channel_id = self.channel_id,
            topic_id, pinned, "updating pinned forum topic"
        );
        let request = MessagesUpdatePinnedForumTopicRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            topic_id: checked_i32(topic_id, "topic_id")?,
            pinned,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_UPDATEPINNEDFORUMTOPIC, request)
            .await?;
        Ok(())
    }

    /// 置顶论坛话题
    pub async fn pin_forum_topic(&self, topic_id: i64) -> Result<()> {
        self.update_pinned_forum_topic(topic_id, true).await
    }

    /// 取消置顶论坛话题
    pub async fn unpin_forum_topic(&self, topic_id: i64) -> Result<()> {
        self.update_pinned_forum_topic(topic_id, false).await
    }

    /// 创建论坛话题
    ///
    /// 映射: `messages.createForumTopic`
    pub async fn create_forum_topic(
        &self,
        title: &str,
        icon_color: Option<i32>,
        icon_emoji_id: Option<i64>,
    ) -> Result<()> {
        if !self.forum_enabled {
            return Err(SdkError::InternalError("forum mode is not enabled".into()));
        }

        let normalized_title = title.trim();
        if normalized_title.is_empty() {
            return Err(SdkError::InternalError(
                "topic title cannot be empty".into(),
            ));
        }

        debug!(
            channel_id = self.channel_id,
            title = normalized_title,
            "creating forum topic"
        );
        let request = MessagesCreateForumTopicRequest {
            title_missing: None,
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            title: normalized_title.to_string(),
            icon_color,
            icon_emoji_id,
            random_id: next_random_id(),
            send_as: None,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_CREATEFORUMTOPIC, request)
            .await?;
        Ok(())
    }

    /// 编辑论坛话题
    ///
    /// 映射: `messages.editForumTopic`
    pub async fn edit_forum_topic(
        &self,
        topic_id: i64,
        title: Option<&str>,
        icon_emoji_id: Option<i64>,
        closed: Option<bool>,
        hidden: Option<bool>,
    ) -> Result<()> {
        if !self.forum_enabled {
            return Err(SdkError::InternalError("forum mode is not enabled".into()));
        }
        if topic_id <= 0 {
            return Err(SdkError::InternalError("topic_id must be positive".into()));
        }

        let title = title.map(|value| value.trim().to_string());
        if matches!(title.as_deref(), Some("")) {
            return Err(SdkError::InternalError(
                "topic title cannot be empty".into(),
            ));
        }

        if title.is_none() && icon_emoji_id.is_none() && closed.is_none() && hidden.is_none() {
            return Err(SdkError::InternalError(
                "at least one forum topic field must be updated".into(),
            ));
        }

        debug!(
            channel_id = self.channel_id,
            topic_id, "editing forum topic"
        );
        let request = MessagesEditForumTopicRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            topic_id: checked_i32(topic_id, "topic_id")?,
            title,
            icon_emoji_id,
            closed,
            hidden,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_EDITFORUMTOPIC, request)
            .await?;
        Ok(())
    }

    /// 拉取论坛话题列表
    ///
    /// 映射: `messages.getForumTopics`
    pub async fn get_forum_topics(
        &self,
        limit: i32,
        query: Option<&str>,
        offset_date: i32,
        offset_id: i32,
        offset_topic: i32,
    ) -> Result<()> {
        if !self.forum_enabled {
            return Err(SdkError::InternalError("forum mode is not enabled".into()));
        }
        if limit <= 0 {
            return Err(SdkError::InternalError("limit must be positive".into()));
        }

        let q = query
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string);

        debug!(channel_id = self.channel_id, limit, "getting forum topics");
        let request = MessagesGetForumTopicsRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            q,
            offset_date,
            offset_id,
            offset_topic,
            limit,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_GETFORUMTOPICS, request)
            .await?;
        Ok(())
    }

    /// 按 ID 拉取论坛话题
    ///
    /// 映射: `messages.getForumTopicsByID`
    pub async fn get_forum_topics_by_id(&self, topic_ids: &[i64]) -> Result<()> {
        if !self.forum_enabled {
            return Err(SdkError::InternalError("forum mode is not enabled".into()));
        }
        if topic_ids.is_empty() {
            return Err(SdkError::InternalError("no topic ids provided".into()));
        }

        debug!(
            channel_id = self.channel_id,
            count = topic_ids.len(),
            "getting forum topics by id"
        );
        let request = MessagesGetForumTopicsByIdRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            topics: checked_i32_vec(topic_ids, "topic_id")?,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_GETFORUMTOPICSBYID, request)
            .await?;
        Ok(())
    }

    /// 删除论坛话题历史
    ///
    /// 映射: `messages.deleteTopicHistory`
    pub async fn delete_forum_topic_history(&self, top_msg_id: i64) -> Result<()> {
        if !self.forum_enabled {
            return Err(SdkError::InternalError("forum mode is not enabled".into()));
        }
        if top_msg_id <= 0 {
            return Err(SdkError::InternalError(
                "top_msg_id must be positive".into(),
            ));
        }

        debug!(
            channel_id = self.channel_id,
            top_msg_id, "deleting forum topic history"
        );
        let request = MessagesDeleteTopicHistoryRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            top_msg_id: checked_i32(top_msg_id, "top_msg_id")?,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_DELETETOPICHISTORY, request)
            .await?;
        Ok(())
    }

    /// 设置“正在输入”状态
    ///
    /// 映射: `messages.setTyping`
    pub async fn set_typing(&self, is_typing: bool) -> Result<()> {
        debug!(
            channel_id = self.channel_id,
            is_typing, "setting typing state in channel"
        );
        let request = MessagesSetTypingRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            top_msg_id: None,
            action: Some(build_typing_action(is_typing)),
        };
        self.send_uk_request(API_METHOD_MESSAGES_SETTYPING, request)
            .await?;
        Ok(())
    }

    /// 标记频道历史为已读
    ///
    /// 映射: `channels.readHistory`
    pub async fn read_history(&self, max_id: i64) -> Result<()> {
        if max_id <= 0 {
            return Err(SdkError::InternalError("max_id must be positive".into()));
        }
        debug!(
            channel_id = self.channel_id,
            max_id, "reading channel history"
        );
        let request = protocol::ChannelsReadHistoryRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            max_id: checked_i32(max_id, "max_id")?,
        };
        self.send_uk_request(UK_METHOD_CHANNELS_READHISTORY, request)
            .await?;
        Ok(())
    }

    /// 标记频道消息内容已读
    ///
    /// 映射: `channels.readMessageContents`
    pub async fn read_message_contents(&self, message_ids: &[i64]) -> Result<()> {
        if message_ids.is_empty() {
            return Err(SdkError::InternalError("no message ids to read".into()));
        }
        debug!(
            channel_id = self.channel_id,
            count = message_ids.len(),
            "reading channel message contents"
        );
        let request = protocol::ChannelsReadMessageContentsRequest {
            channel: Some(input_channel(self.channel_id, self.access_hash)),
            id: checked_i32_vec(message_ids, "message_id")?,
        };
        self.send_uk_request(UK_METHOD_CHANNELS_READMESSAGECONTENTS, request)
            .await?;
        Ok(())
    }

    /// 确认客户端已接收至 `max_id` 的通知消息
    ///
    /// 映射: `messages.receivedMessages`
    pub async fn received_messages(&self, max_id: i64) -> Result<()> {
        if max_id <= 0 {
            return Err(SdkError::InternalError("max_id must be positive".into()));
        }
        debug!(
            channel_id = self.channel_id,
            max_id, "acknowledging received messages in channel"
        );
        let request = MessagesReceivedMessagesRequest {
            max_id: checked_i32(max_id, "max_id")?,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_RECEIVEDMESSAGES, request)
            .await?;
        Ok(())
    }

    /// 拉取频道消息浏览量
    ///
    /// 映射: `messages.getMessagesViews`
    pub async fn get_message_views(
        &self,
        message_ids: &[i64],
        increment: bool,
    ) -> Result<Vec<i32>> {
        if message_ids.is_empty() {
            return Err(SdkError::InternalError("no message ids provided".into()));
        }
        if message_ids.len() > 200 {
            return Err(SdkError::InternalError(
                "messages.getMessagesViews id batch size cannot exceed 200".into(),
            ));
        }
        let request = MessagesGetMessagesViewsRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            id: checked_i32_vec(message_ids, "message_id")?,
            increment,
        };
        let response: protocol::MessagesGetMessagesViewsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETMESSAGESVIEWS, request)
            .await?;
        extract_message_view_counts(response)
    }

    /// 拉取频道消息浏览量摘要
    ///
    /// 映射: `messages.getMessagesViews`
    pub async fn get_message_views_summary(
        &self,
        message_ids: &[i64],
        increment: bool,
    ) -> Result<Vec<MessageViewSummary>> {
        if message_ids.is_empty() {
            return Err(SdkError::InternalError("no message ids provided".into()));
        }
        if message_ids.len() > 200 {
            return Err(SdkError::InternalError(
                "messages.getMessagesViews id batch size cannot exceed 200".into(),
            ));
        }
        let request = MessagesGetMessagesViewsRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            id: checked_i32_vec(message_ids, "message_id")?,
            increment,
        };
        let response: protocol::MessagesGetMessagesViewsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETMESSAGESVIEWS, request)
            .await?;
        extract_message_views_summary(response, message_ids)
    }

    /// 拉取频道消息线程回复数量（按消息）
    ///
    /// 映射: `messages.getReplies`
    pub async fn get_replies_count(&self, msg_id: i64, limit: i32, offset_id: i32) -> Result<i32> {
        if msg_id <= 0 {
            return Err(SdkError::InternalError("msg_id must be positive".into()));
        }
        if limit <= 0 {
            return Err(SdkError::InternalError("limit must be positive".into()));
        }
        let request = MessagesGetRepliesRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            msg_id: checked_i32(msg_id, "msg_id")?,
            offset_id,
            offset_date: 0,
            add_offset: 0,
            limit,
            max_id: 0,
            min_id: 0,
            hash: 0,
        };
        let response: protocol::MessagesGetRepliesResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETREPLIES, request)
            .await?;
        extract_messages_count(response)
    }

    /// 拉取频道消息线程回复摘要（按消息）
    ///
    /// 映射: `messages.getReplies`
    pub async fn get_replies_summary(
        &self,
        msg_id: i64,
        limit: i32,
        offset_id: i32,
    ) -> Result<Vec<ReplySummary>> {
        if msg_id <= 0 {
            return Err(SdkError::InternalError("msg_id must be positive".into()));
        }
        if limit <= 0 {
            return Err(SdkError::InternalError("limit must be positive".into()));
        }
        let request = MessagesGetRepliesRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            msg_id: checked_i32(msg_id, "msg_id")?,
            offset_id,
            offset_date: 0,
            add_offset: 0,
            limit,
            max_id: 0,
            min_id: 0,
            hash: 0,
        };
        let response: protocol::MessagesGetRepliesResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETREPLIES, request)
            .await?;
        extract_replies_summary(response)
    }

    /// 拉取频道提及未读数量
    ///
    /// 映射: `messages.getUnreadMentions`
    pub async fn get_unread_mentions_count(
        &self,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> Result<i32> {
        if limit <= 0 {
            return Err(SdkError::InternalError("limit must be positive".into()));
        }
        let request = MessagesGetUnreadMentionsRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            top_msg_id,
            offset_id,
            add_offset: 0,
            limit,
            max_id: 0,
            min_id: 0,
        };
        let response: MessagesGetUnreadMentionsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETUNREADMENTIONS, request)
            .await?;
        extract_unread_mentions_count(response)
    }

    /// 拉取频道提及未读摘要
    ///
    /// 映射: `messages.getUnreadMentions`
    pub async fn get_unread_mentions_summary(
        &self,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> Result<Vec<UnreadMentionSummary>> {
        if limit <= 0 {
            return Err(SdkError::InternalError("limit must be positive".into()));
        }
        let request = MessagesGetUnreadMentionsRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            top_msg_id,
            offset_id,
            add_offset: 0,
            limit,
            max_id: 0,
            min_id: 0,
        };
        let response: MessagesGetUnreadMentionsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETUNREADMENTIONS, request)
            .await?;
        extract_unread_mentions_summary(response)
    }

    /// 拉取频道最近位置消息数量
    ///
    /// 映射: `messages.getRecentLocations`
    pub async fn get_recent_locations_count(&self, limit: i32, hash: i64) -> Result<i32> {
        if limit <= 0 {
            return Err(SdkError::InternalError("limit must be positive".into()));
        }
        let request = MessagesGetRecentLocationsRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            limit,
            hash,
        };
        let response: MessagesGetRecentLocationsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETRECENTLOCATIONS, request)
            .await?;
        extract_recent_locations_count(response)
    }

    /// 拉取频道最近位置消息摘要
    ///
    /// 映射: `messages.getRecentLocations`
    pub async fn get_recent_locations_summary(
        &self,
        limit: i32,
        hash: i64,
    ) -> Result<Vec<RecentLocationSummary>> {
        if limit <= 0 {
            return Err(SdkError::InternalError("limit must be positive".into()));
        }
        let request = MessagesGetRecentLocationsRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            limit,
            hash,
        };
        let response: MessagesGetRecentLocationsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETRECENTLOCATIONS, request)
            .await?;
        extract_recent_locations_summary(response)
    }

    /// 拉取频道 settings 相关实体数量
    ///
    /// 映射: `messages.getPeerSettings`
    pub async fn get_peer_settings_related_count(&self) -> Result<i32> {
        let request = MessagesGetPeerSettingsRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
        };
        let response: MessagesGetPeerSettingsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETPEERSETTINGS, request)
            .await?;
        extract_peer_settings_related_count(response)
    }

    /// 拉取频道 settings 摘要
    ///
    /// 映射: `messages.getPeerSettings`
    pub async fn get_peer_settings_summary(&self) -> Result<PeerSettingsSummary> {
        let request = MessagesGetPeerSettingsRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
        };
        let response: MessagesGetPeerSettingsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETPEERSETTINGS, request)
            .await?;
        extract_peer_settings_summary(response)
    }

    /// 拉取频道对话摘要数量
    ///
    /// 映射: `messages.getPeerDialogs`
    pub async fn get_peer_dialogs_count(&self) -> Result<i32> {
        let request = MessagesGetPeerDialogsRequest {
            session_ref: None,
            peers: vec![InputDialogPeer {
                kind: Some(protocol::input_dialog_peer::Kind::InputDialogPeer(
                    InputDialogPeerCtor {
                        peer: Some(input_peer_channel_with_app_id(
                            self.channel_id,
                            self.access_hash,
                            self.app_id,
                        )),
                    },
                )),
            }],
        };
        let response: MessagesGetPeerDialogsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETPEERDIALOGS, request)
            .await?;
        extract_peer_dialogs_count(response)
    }

    /// 拉取频道对话摘要
    ///
    /// 映射: `messages.getPeerDialogs`
    pub async fn get_peer_dialogs_summary(&self) -> Result<Vec<PeerDialogSummary>> {
        let request = MessagesGetPeerDialogsRequest {
            session_ref: None,
            peers: vec![InputDialogPeer {
                kind: Some(protocol::input_dialog_peer::Kind::InputDialogPeer(
                    InputDialogPeerCtor {
                        peer: Some(input_peer_channel_with_app_id(
                            self.channel_id,
                            self.access_hash,
                            self.app_id,
                        )),
                    },
                )),
            }],
        };
        let response: MessagesGetPeerDialogsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETPEERDIALOGS, request)
            .await?;
        extract_peer_dialogs_summary(response)
    }

    /// 拉取频道 dialog filters 数量
    ///
    /// 映射: `messages.getDialogFilters`
    pub async fn get_dialog_filters_count(&self) -> Result<i32> {
        let response: protocol::MessagesGetDialogFiltersResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETDIALOGFILTERS,
                protocol::MessagesGetDialogFiltersRequest {},
            )
            .await?;
        extract_dialog_filters_count(response)
    }

    /// 拉取频道 unread marks 数量
    ///
    /// 映射: `messages.getDialogUnreadMarks`
    pub async fn get_dialog_unread_marks_count(&self) -> Result<i32> {
        let response: protocol::MessagesGetDialogUnreadMarksResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETDIALOGUNREADMARKS,
                protocol::MessagesGetDialogUnreadMarksRequest {
                    parent_peer: Some(input_peer_channel_with_app_id(
                        self.channel_id,
                        self.access_hash,
                        self.app_id,
                    )),
                },
            )
            .await?;
        extract_dialog_unread_marks_count(response)
    }

    /// 拉取频道 unread marks 摘要
    ///
    /// 映射: `messages.getDialogUnreadMarks`
    pub async fn get_dialog_unread_marks_summary(&self) -> Result<Vec<DialogUnreadMarkSummary>> {
        let response: protocol::MessagesGetDialogUnreadMarksResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETDIALOGUNREADMARKS,
                protocol::MessagesGetDialogUnreadMarksRequest {
                    parent_peer: Some(input_peer_channel_with_app_id(
                        self.channel_id,
                        self.access_hash,
                        self.app_id,
                    )),
                },
            )
            .await?;
        Ok(extract_dialog_unread_marks_summary(response))
    }

    /// 设置频道会话 dialog unread 标记
    ///
    /// 映射: `messages.markDialogUnread`
    pub async fn mark_dialog_unread(&self, unread: bool) -> Result<bool> {
        let response: MessagesMarkDialogUnreadResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_MARKDIALOGUNREAD,
                MessagesMarkDialogUnreadRequest {
                    unread: Some(unread),
                    parent_peer: Some(input_peer_channel_with_app_id(
                        self.channel_id,
                        self.access_hash,
                        self.app_id,
                    )),
                    peer: Some(input_dialog_peer(input_peer_channel_with_app_id(
                        self.channel_id,
                        self.access_hash,
                        self.app_id,
                    ))),
                },
            )
            .await?;
        Ok(response.result)
    }

    /// 拉取频道保存对话数量
    ///
    /// 映射: `messages.getSavedDialogs`
    pub async fn get_saved_dialogs_count(&self, limit: i32, hash: i64) -> Result<i32> {
        if limit <= 0 {
            return Err(SdkError::InternalError("limit must be positive".into()));
        }
        let response: protocol::MessagesGetSavedDialogsResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETSAVEDDIALOGS,
                protocol::MessagesGetSavedDialogsRequest {
                    exclude_pinned: None,
                    parent_peer: None,
                    offset_date: 0,
                    offset_id: 0,
                    offset_peer: Some(input_peer_channel_with_app_id(
                        self.channel_id,
                        self.access_hash,
                        self.app_id,
                    )),
                    limit,
                    hash,
                },
            )
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogs result".into())
        })?;
        extract_saved_dialogs_count(result)
    }

    /// 拉取频道保存对话摘要
    ///
    /// 映射: `messages.getSavedDialogs`
    pub async fn get_saved_dialogs_summary(
        &self,
        limit: i32,
        hash: i64,
    ) -> Result<Vec<SavedDialogSummary>> {
        if limit <= 0 {
            return Err(SdkError::InternalError("limit must be positive".into()));
        }
        let response: protocol::MessagesGetSavedDialogsResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETSAVEDDIALOGS,
                protocol::MessagesGetSavedDialogsRequest {
                    exclude_pinned: None,
                    parent_peer: None,
                    offset_date: 0,
                    offset_id: 0,
                    offset_peer: Some(input_peer_channel_with_app_id(
                        self.channel_id,
                        self.access_hash,
                        self.app_id,
                    )),
                    limit,
                    hash,
                },
            )
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogs result".into())
        })?;
        Ok(extract_saved_dialogs_summary(result))
    }

    /// 拉取频道按 ID 查询保存对话数量
    ///
    /// 映射: `messages.getSavedDialogsByID`
    pub async fn get_saved_dialogs_by_id_count(&self) -> Result<i32> {
        let response: protocol::MessagesGetSavedDialogsByIdResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETSAVEDDIALOGSBYID,
                protocol::MessagesGetSavedDialogsByIdRequest {
                    parent_peer: None,
                    ids: vec![input_peer_channel_with_app_id(
                        self.channel_id,
                        self.access_hash,
                        self.app_id,
                    )],
                },
            )
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogsByID result".into())
        })?;
        extract_saved_dialogs_count(result)
    }

    /// 拉取频道按 ID 查询保存对话摘要
    ///
    /// 映射: `messages.getSavedDialogsByID`
    pub async fn get_saved_dialogs_by_id_summary(&self) -> Result<Vec<SavedDialogSummary>> {
        let response: protocol::MessagesGetSavedDialogsByIdResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETSAVEDDIALOGSBYID,
                protocol::MessagesGetSavedDialogsByIdRequest {
                    parent_peer: None,
                    ids: vec![input_peer_channel_with_app_id(
                        self.channel_id,
                        self.access_hash,
                        self.app_id,
                    )],
                },
            )
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogsByID result".into())
        })?;
        Ok(extract_saved_dialogs_summary(result))
    }

    /// 拉取频道会话置顶保存对话数量
    ///
    /// 映射: `messages.getPinnedSavedDialogs`
    pub async fn get_pinned_saved_dialogs_count(&self) -> Result<i32> {
        let response: protocol::MessagesGetPinnedSavedDialogsResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETPINNEDSAVEDDIALOGS,
                protocol::MessagesGetPinnedSavedDialogsRequest {},
            )
            .await?;
        extract_saved_dialogs_count(response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getPinnedSavedDialogs result".into())
        })?)
    }

    /// 设置频道会话保存对话置顶状态
    ///
    /// 映射: `messages.toggleSavedDialogPin`
    pub async fn toggle_saved_dialog_pin(&self, pinned: bool) -> Result<bool> {
        let response: protocol::MessagesToggleSavedDialogPinResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_TOGGLESAVEDDIALOGPIN,
                protocol::MessagesToggleSavedDialogPinRequest {
                    pinned: Some(pinned),
                    peer: Some(input_dialog_peer(input_peer_channel_with_app_id(
                        self.channel_id,
                        self.access_hash,
                        self.app_id,
                    ))),
                },
            )
            .await?;
        Ok(response.result)
    }

    /// 重排频道会话保存对话置顶顺序（当前会话）
    ///
    /// 映射: `messages.reorderPinnedSavedDialogs`
    pub async fn reorder_pinned_saved_dialogs(&self, force: bool) -> Result<bool> {
        let response: protocol::MessagesReorderPinnedSavedDialogsResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_REORDERPINNEDSAVEDDIALOGS,
                protocol::MessagesReorderPinnedSavedDialogsRequest {
                    force: Some(force),
                    order: vec![input_dialog_peer(input_peer_channel_with_app_id(
                        self.channel_id,
                        self.access_hash,
                        self.app_id,
                    ))],
                },
            )
            .await?;
        Ok(response.result)
    }

    /// 拉取频道消息讨论摘要（单条消息）
    ///
    /// 映射: `messages.getDiscussionMessage`
    pub async fn get_discussion_unread_count(&self, msg_id: i64) -> Result<i32> {
        if msg_id <= 0 {
            return Err(SdkError::InternalError("msg_id must be positive".into()));
        }
        let request = MessagesGetDiscussionMessageRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            msg_id: checked_i32(msg_id, "msg_id")?,
        };
        let response: MessagesGetDiscussionMessageResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETDISCUSSIONMESSAGE, request)
            .await?;
        extract_discussion_unread_count(response)
    }

    /// 拉取频道消息讨论详情摘要（单条消息）
    ///
    /// 映射: `messages.getDiscussionMessage`
    pub async fn get_discussion_summary(&self, msg_id: i64) -> Result<DiscussionSummary> {
        if msg_id <= 0 {
            return Err(SdkError::InternalError("msg_id must be positive".into()));
        }
        let request = MessagesGetDiscussionMessageRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            msg_id: checked_i32(msg_id, "msg_id")?,
        };
        let response: MessagesGetDiscussionMessageResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETDISCUSSIONMESSAGE, request)
            .await?;
        extract_discussion_summary(response)
    }

    /// 标记频道消息讨论已读
    ///
    /// 映射: `messages.readDiscussion`
    pub async fn read_discussion(&self, msg_id: i64, read_max_id: i64) -> Result<bool> {
        if msg_id <= 0 {
            return Err(SdkError::InternalError("msg_id must be positive".into()));
        }
        if read_max_id <= 0 {
            return Err(SdkError::InternalError(
                "read_max_id must be positive".into(),
            ));
        }
        let request = MessagesReadDiscussionRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            msg_id: checked_i32(msg_id, "msg_id")?,
            read_max_id: checked_i32(read_max_id, "read_max_id")?,
        };
        let response: MessagesReadDiscussionResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_READDISCUSSION, request)
            .await?;
        Ok(response.result)
    }

    /// 标记频道提及已读
    ///
    /// 映射: `messages.readMentions`
    pub async fn read_mentions(&self, top_msg_id: Option<i32>) -> Result<i32> {
        let request = MessagesReadMentionsRequest {
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            top_msg_id,
        };
        let response: MessagesReadMentionsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_READMENTIONS, request)
            .await?;
        extract_read_mentions_pts(response)
    }

    /// 发送频道多媒体消息
    ///
    /// 映射: `messages.sendMultiMedia`
    pub async fn send_multi_media(&self, multi_media: Vec<InputSingleMedia>) -> Result<i64> {
        validate_input_single_media_items(&multi_media)?;
        let request = MessagesSendMultiMediaRequest {
            silent: None,
            background: None,
            clear_draft: None,
            noforwards: None,
            update_stickersets_order: None,
            invert_media: None,
            allow_paid_floodskip: None,
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            reply_to: None,
            multi_media,
            schedule_date: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
        };
        self.send_uk_request(API_METHOD_MESSAGES_SENDMULTIMEDIA, request)
            .await
    }

    /// 对频道消息发送表态
    ///
    /// 映射: `messages.sendReaction`
    pub async fn send_reaction(
        &self,
        message_id: i64,
        emojis: &[&str],
        big: bool,
        add_to_recent: bool,
    ) -> Result<()> {
        if message_id <= 0 {
            return Err(SdkError::InternalError(
                "message_id must be positive".into(),
            ));
        }

        debug!(
            channel_id = self.channel_id,
            message_id,
            reaction_count = emojis.len(),
            "sending reaction in channel"
        );
        let request = MessagesSendReactionRequest {
            big: big.then_some(true),
            add_to_recent: add_to_recent.then_some(true),
            peer: Some(input_peer_channel_with_app_id(
                self.channel_id,
                self.access_hash,
                self.app_id,
            )),
            msg_id: checked_i32(message_id, "message_id")?,
            reaction: build_emoji_reactions(emojis)?,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_SENDREACTION, request)
            .await?;
        Ok(())
    }
}
