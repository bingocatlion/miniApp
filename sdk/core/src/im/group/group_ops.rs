// ============================================================================
// GroupSession (≤200 人)
// ============================================================================

/// 群组管理权限位（对应 im-protocol ChatAdminRights）
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct ChatAdminRights {
    pub change_info: bool,
    pub post_messages: bool,
    pub edit_messages: bool,
    pub delete_messages: bool,
    pub ban_users: bool,
    pub invite_users: bool,
    pub pin_messages: bool,
    pub manage_topics: bool,
    pub add_admins: bool,
}

impl ChatAdminRights {
    /// 将权限编码为 i64 位掩码
    pub fn to_bitmask(&self) -> i64 {
        let mut mask: i64 = 0;
        if self.change_info {
            mask |= 1 << 0;
        }
        if self.post_messages {
            mask |= 1 << 1;
        }
        if self.edit_messages {
            mask |= 1 << 2;
        }
        if self.delete_messages {
            mask |= 1 << 3;
        }
        if self.ban_users {
            mask |= 1 << 4;
        }
        if self.invite_users {
            mask |= 1 << 5;
        }
        if self.pin_messages {
            mask |= 1 << 7;
        }
        if self.manage_topics {
            mask |= 1 << 8;
        }
        if self.add_admins {
            mask |= 1 << 9;
        }
        mask
    }

    pub fn all() -> Self {
        Self {
            change_info: true,
            post_messages: true,
            edit_messages: true,
            delete_messages: true,
            ban_users: true,
            invite_users: true,
            pin_messages: true,
            manage_topics: true,
            add_admins: true,
        }
    }
}

/// 群组会话（映射 messages.* UK 方法）
///
/// 用于 ≤200 人的写扩散群聊。
/// 所有方法最终通过 im-protocol client RPC 发出请求。
#[cfg(feature = "im-group")]
pub struct GroupSession {
    /// 群 ID
    chat_id: i64,
    /// 当前用户 ID
    user_id: i64,
    /// 租户/应用隔离 ID（0 表示未指定）
    app_id: i64,
    /// 群标题（本地缓存）
    title: String,
    /// 成员数（本地缓存）
    participant_count: i32,
    /// 会话 RPC 传输
    rpc_transport: Arc<dyn SessionRpcTransport>,
}

#[cfg(feature = "im-group")]
impl GroupSession {
    pub fn new(chat_id: i64, user_id: i64, title: String, participant_count: i32) -> Self {
        Self::new_with_app_id(chat_id, user_id, 0, title, participant_count)
    }

    pub fn new_with_app_id(
        chat_id: i64,
        user_id: i64,
        app_id: i64,
        title: String,
        participant_count: i32,
    ) -> Self {
        Self::with_transport_with_app_id(
            chat_id,
            user_id,
            app_id,
            title,
            participant_count,
            Arc::new(LocalRequestIdTransport),
        )
    }

    pub fn with_transport(
        chat_id: i64,
        user_id: i64,
        title: String,
        participant_count: i32,
        rpc_transport: Arc<dyn SessionRpcTransport>,
    ) -> Self {
        Self::with_transport_with_app_id(
            chat_id,
            user_id,
            0,
            title,
            participant_count,
            rpc_transport,
        )
    }

    pub fn with_transport_with_app_id(
        chat_id: i64,
        user_id: i64,
        app_id: i64,
        title: String,
        participant_count: i32,
        rpc_transport: Arc<dyn SessionRpcTransport>,
    ) -> Self {
        Self {
            chat_id,
            user_id,
            app_id,
            title,
            participant_count,
            rpc_transport,
        }
    }

    pub fn from_runtime(
        chat_id: i64,
        user_id: i64,
        title: String,
        participant_count: i32,
        runtime: &ProtocolClientRuntime,
    ) -> Self {
        Self::from_runtime_with_app_id(chat_id, user_id, 0, title, participant_count, runtime)
    }

    pub fn from_runtime_with_app_id(
        chat_id: i64,
        user_id: i64,
        app_id: i64,
        title: String,
        participant_count: i32,
        runtime: &ProtocolClientRuntime,
    ) -> Self {
        Self::with_transport_with_app_id(
            chat_id,
            user_id,
            app_id,
            title,
            participant_count,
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

    pub fn chat_id(&self) -> i64 {
        self.chat_id
    }

    pub fn app_id(&self) -> i64 {
        self.app_id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn participant_count(&self) -> i32 {
        self.participant_count
    }

    /// 发送消息到群聊
    ///
    /// 映射: `messages.sendMessage` (peer = inputPeerChat)
    pub async fn send_message(&self, content: &str) -> Result<i64> {
        if content.is_empty() {
            return Err(SdkError::InternalError(
                "message content cannot be empty".into(),
            ));
        }

        debug!(chat_id = self.chat_id, "sending message to group");

        let request = MessagesSendMessageRequest {
            no_webpage: None,
            silent: None,
            background: None,
            clear_draft: None,
            noforwards: None,
            update_stickersets_order: None,
            invert_media: None,
            allow_paid_floodskip: None,
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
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

    /// 创建组局卡片（协议 API: `API_MATCHMAKING_CREATE`）
    pub async fn create_matchmaking(
        &self,
        options: MatchmakingCreateOptions,
    ) -> Result<MatchmakingCreateResponse> {
        let title = options.title.trim();
        if title.is_empty() {
            return Err(SdkError::InternalError(
                "matchmaking title cannot be empty".into(),
            ));
        }
        let game = options.game.trim();
        if game.is_empty() {
            return Err(SdkError::InternalError(
                "matchmaking game cannot be empty".into(),
            ));
        }
        if !(2..=200).contains(&options.total_seats) {
            return Err(SdkError::InternalError(
                "matchmaking total_seats must be in 2..=200".into(),
            ));
        }

        let settings = options.card_options.map(|card| UkMatchmakingCardSettings {
            rank_requirement: normalize_optional_string(card.rank_requirement),
            voice_preference: normalize_optional_string(card.voice_preference),
            goal: normalize_optional_string(card.goal),
            requirements: normalize_optional_string(card.requirements),
            region: normalize_optional_string(card.region),
            language: normalize_optional_string(card.language),
            start_time: card.start_time,
        });
        let request = UkMatchmakingCreateRequest {
            chat_id: self.chat_id,
            title: title.to_string(),
            game: game.to_string(),
            mode: normalize_optional_string(options.mode),
            rank: normalize_optional_string(options.rank),
            start_time: options.start_time,
            total_seats: options.total_seats,
            creator_id: self.user_id,
            template_id: options.template_id,
            settings,
            metadata_json: normalize_optional_string(options.metadata_json),
        };
        self.send_uk_request_with_response(API_METHOD_MATCHMAKING_CREATE, request)
            .await
    }

    /// 加入组局（协议 API: `API_MATCHMAKING_JOIN`）
    pub async fn join_matchmaking(&self, matchmaking_id: i64) -> Result<MatchmakingActionResponse> {
        let request = UkMatchmakingActionRequest {
            matchmaking_id,
            user_id: self.user_id,
        };
        self.send_uk_request_with_response(API_METHOD_MATCHMAKING_JOIN, request)
            .await
    }

    /// 退出组局（协议 API: `API_MATCHMAKING_LEAVE`）
    pub async fn leave_matchmaking(
        &self,
        matchmaking_id: i64,
    ) -> Result<MatchmakingActionResponse> {
        let request = UkMatchmakingActionRequest {
            matchmaking_id,
            user_id: self.user_id,
        };
        self.send_uk_request_with_response(API_METHOD_MATCHMAKING_LEAVE, request)
            .await
    }

    /// 结束组局（协议 API: `API_MATCHMAKING_FINISH`）
    pub async fn finish_matchmaking(
        &self,
        matchmaking_id: i64,
    ) -> Result<MatchmakingActionResponse> {
        let request = UkMatchmakingActionRequest {
            matchmaking_id,
            user_id: self.user_id,
        };
        self.send_uk_request_with_response(API_METHOD_MATCHMAKING_FINISH, request)
            .await
    }

    /// 取消组局（协议 API: `API_MATCHMAKING_CANCEL`）
    pub async fn cancel_matchmaking(
        &self,
        matchmaking_id: i64,
    ) -> Result<MatchmakingActionResponse> {
        let request = UkMatchmakingActionRequest {
            matchmaking_id,
            user_id: self.user_id,
        };
        self.send_uk_request_with_response(API_METHOD_MATCHMAKING_CANCEL, request)
            .await
    }

    /// 查询组局详情（协议 API: `API_MATCHMAKING_GET`）
    pub async fn get_matchmaking(&self, matchmaking_id: i64) -> Result<MatchmakingGetResponse> {
        let request = UkMatchmakingGetRequest { matchmaking_id };
        self.send_uk_request_with_response(API_METHOD_MATCHMAKING_GET, request)
            .await
    }

    /// 搜索组局（协议 API: `API_MATCHMAKING_SEARCH`）
    pub async fn search_matchmaking(
        &self,
        options: MatchmakingSearchOptions,
    ) -> Result<MatchmakingSearchResponse> {
        let request = UkMatchmakingSearchRequest {
            game: normalize_optional_string(options.game),
            mode: normalize_optional_string(options.mode),
            status: options.status.map(to_proto_matchmaking_status),
            sort: options.sort.map(to_proto_matchmaking_sort),
            preferred_creator_ids: normalize_preferred_creator_ids(options.preferred_creator_ids),
            creator_id: options.creator_id,
            has_open_seats: options.has_open_seats,
            start_time_after: options.start_time_after,
            start_time_before: options.start_time_before,
            page: options.page,
            page_size: options.page_size,
        };
        self.send_uk_request_with_response(API_METHOD_MATCHMAKING_SEARCH, request)
            .await
    }

    /// 编辑群标题
    ///
    /// 映射: `messages.editChatTitle`
    pub async fn edit_title(&mut self, new_title: &str) -> Result<()> {
        if new_title.trim().is_empty() {
            return Err(SdkError::InternalError("title cannot be empty".into()));
        }

        debug!(chat_id = self.chat_id, new_title, "editing group title");

        let request = MessagesEditChatTitleRequest {
            chat_id: self.chat_id,
            title: new_title.to_string(),
        };
        self.send_uk_request(UK_METHOD_MESSAGES_EDITCHATTITLE, request)
            .await?;
        self.title = new_title.to_string();
        Ok(())
    }

    /// 编辑群介绍
    ///
    /// 映射: `messages.editChatAbout`
    pub async fn edit_about(&self, about: &str) -> Result<()> {
        debug!(chat_id = self.chat_id, "editing group about");
        let request = MessagesEditChatAboutRequest {
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            about: about.to_string(),
        };
        self.send_uk_request(UK_METHOD_MESSAGES_EDITCHATABOUT, request)
            .await?;
        Ok(())
    }

    /// 邀请用户加入群聊
    ///
    /// 映射: `messages.addChatUser`
    pub async fn invite_user(&mut self, target_user_id: i64) -> Result<()> {
        debug!(
            chat_id = self.chat_id,
            target_user_id, "inviting user to group"
        );

        // 检查是否将超过 200 人
        if self.participant_count >= 200 {
            warn!(
                chat_id = self.chat_id,
                "group at capacity (200), consider migrating to channel"
            );
            return Err(SdkError::InternalError(
                "group is at maximum capacity (200)".into(),
            ));
        }

        let request = MessagesAddChatUserRequest {
            chat_id: self.chat_id,
            user_id: Some(input_user(target_user_id)),
            fwd_limit: 0,
            operation_id: None,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_ADDCHATUSER, request)
            .await?;
        self.participant_count += 1;
        Ok(())
    }

    /// 移除群成员
    ///
    /// 映射: `messages.deleteChatUser`
    pub async fn remove_user(&mut self, target_user_id: i64) -> Result<()> {
        debug!(
            chat_id = self.chat_id,
            target_user_id, "removing user from group"
        );
        let request = MessagesDeleteChatUserRequest {
            revoke_history: None,
            chat_id: self.chat_id,
            user_id: Some(input_user(target_user_id)),
            operation_id: None,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_DELETECHATUSER, request)
            .await?;
        self.participant_count = (self.participant_count - 1).max(0);
        Ok(())
    }

    /// 退出群聊
    ///
    /// 映射: `messages.deleteChatUser` (target = self)
    pub async fn leave(&mut self) -> Result<()> {
        info!(chat_id = self.chat_id, "leaving group");
        let request = MessagesDeleteChatUserRequest {
            revoke_history: None,
            chat_id: self.chat_id,
            user_id: Some(input_user(self.user_id)),
            operation_id: None,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_DELETECHATUSER, request)
            .await?;
        self.participant_count = (self.participant_count - 1).max(0);
        Ok(())
    }

    /// 设置/取消管理员
    ///
    /// 映射: `messages.editChatAdmin`
    pub async fn set_admin(&self, target_user_id: i64, is_admin: bool) -> Result<()> {
        debug!(
            chat_id = self.chat_id,
            target_user_id, is_admin, "setting admin"
        );
        let request = MessagesEditChatAdminRequest {
            chat_id: self.chat_id,
            user_id: Some(input_user(target_user_id)),
            is_admin,
            operation_id: None,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_EDITCHATADMIN, request)
            .await?;
        Ok(())
    }

    /// 删除群聊
    ///
    /// 映射: `messages.deleteChat`
    pub async fn delete(&self) -> Result<()> {
        info!(chat_id = self.chat_id, "deleting group");
        let request = MessagesDeleteChatRequest {
            chat_id: self.chat_id,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_DELETECHAT, request)
            .await?;
        Ok(())
    }

    /// 编辑消息
    ///
    /// 映射: `messages.editMessage` (method_id = 1374175969)
    pub async fn edit_message(&self, message_id: i64, new_content: &str) -> Result<()> {
        if new_content.is_empty() {
            return Err(SdkError::InternalError(
                "edited content cannot be empty".into(),
            ));
        }
        debug!(
            chat_id = self.chat_id,
            message_id, "editing message in group"
        );
        let request = MessagesEditMessageRequest {
            no_webpage: None,
            invert_media: None,
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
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

    /// 删除消息
    ///
    /// 映射: `messages.deleteMessages` (method_id = -443640366)
    pub async fn delete_messages(&self, message_ids: &[i64], revoke: bool) -> Result<()> {
        if message_ids.is_empty() {
            return Err(SdkError::InternalError("no messages to delete".into()));
        }
        debug!(
            chat_id = self.chat_id,
            count = message_ids.len(),
            revoke,
            "deleting messages in group"
        );
        let request = MessagesDeleteMessagesRequest {
            revoke: revoke.then_some(true),
            id: checked_i32_vec(message_ids, "message_id")?,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_DELETEMESSAGES, request)
            .await?;
        Ok(())
    }

    /// 撤回消息（2 分钟窗口内有效）
    ///
    /// 客户端侧做时间窗口预检查，服务端也会做二次校验。
    ///
    /// 映射: `messages.deleteMessages` + revoke = true
    pub async fn recall_message(
        &self,
        message_id: i64,
        sent_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<()> {
        let elapsed = crate::time::utc_now().signed_duration_since(sent_at);
        if elapsed.num_seconds() > 120 {
            return Err(SdkError::InternalError(
                "cannot recall message: 2 minute window has expired".into(),
            ));
        }
        debug!(chat_id = self.chat_id, message_id, "recalling message");
        self.delete_messages(&[message_id], true).await
    }

    /// 置顶/取消置顶消息
    ///
    /// 映射: `messages.updatePinnedMessage` (method_id = -760547348)
    pub async fn pin_message(&self, message_id: i64, unpin: bool, silent: bool) -> Result<()> {
        debug!(
            chat_id = self.chat_id,
            message_id, unpin, silent, "pin/unpin message in group"
        );
        let request = MessagesUpdatePinnedMessageRequest {
            silent: silent.then_some(true),
            unpin: unpin.then_some(true),
            pm_oneside: None,
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            id: checked_i32(message_id, "message_id")?,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_UPDATEPINNEDMESSAGE, request)
            .await?;
        Ok(())
    }

    /// 设置“正在输入”状态
    ///
    /// 映射: `messages.setTyping`
    pub async fn set_typing(&self, is_typing: bool) -> Result<()> {
        debug!(
            chat_id = self.chat_id,
            is_typing, "setting typing state in group"
        );
        let request = MessagesSetTypingRequest {
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            top_msg_id: None,
            action: Some(build_typing_action(is_typing)),
        };
        self.send_uk_request(API_METHOD_MESSAGES_SETTYPING, request)
            .await?;
        Ok(())
    }

    /// 标记群会话历史为已读
    ///
    /// 映射: `messages.readHistory`
    pub async fn read_history(&self, max_id: i64) -> Result<()> {
        if max_id <= 0 {
            return Err(SdkError::InternalError("max_id must be positive".into()));
        }
        debug!(chat_id = self.chat_id, max_id, "reading group history");
        let request = MessagesReadHistoryRequest {
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            max_id: checked_i32(max_id, "max_id")?,
            ..Default::default()
        };
        self.send_uk_request(UK_METHOD_MESSAGES_READHISTORY, request)
            .await?;
        Ok(())
    }

    /// 标记群会话消息内容已读
    ///
    /// 映射: `messages.readMessageContents`
    pub async fn read_message_contents(&self, message_ids: &[i64]) -> Result<()> {
        if message_ids.is_empty() {
            return Err(SdkError::InternalError("no message ids to read".into()));
        }
        debug!(
            chat_id = self.chat_id,
            count = message_ids.len(),
            "reading group message contents"
        );
        let request = MessagesReadMessageContentsRequest {
            id: checked_i32_vec(message_ids, "message_id")?,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_READMESSAGECONTENTS, request)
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
            chat_id = self.chat_id,
            max_id, "acknowledging received messages in group"
        );
        let request = MessagesReceivedMessagesRequest {
            max_id: checked_i32(max_id, "max_id")?,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_RECEIVEDMESSAGES, request)
            .await?;
        Ok(())
    }

    /// 拉取群消息浏览量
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
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            id: checked_i32_vec(message_ids, "message_id")?,
            increment,
        };
        let response: protocol::MessagesGetMessagesViewsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETMESSAGESVIEWS, request)
            .await?;
        extract_message_view_counts(response)
    }

    /// 拉取群消息浏览量摘要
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
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            id: checked_i32_vec(message_ids, "message_id")?,
            increment,
        };
        let response: protocol::MessagesGetMessagesViewsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETMESSAGESVIEWS, request)
            .await?;
        extract_message_views_summary(response, message_ids)
    }

    /// 拉取群消息线程回复数量（按消息）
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
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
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

    /// 拉取群消息线程回复摘要（按消息）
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
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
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

    /// 拉取群会话提及未读数量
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
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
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

    /// 拉取群会话提及未读摘要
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
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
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

    /// 拉取群会话最近位置消息数量
    ///
    /// 映射: `messages.getRecentLocations`
    pub async fn get_recent_locations_count(&self, limit: i32, hash: i64) -> Result<i32> {
        if limit <= 0 {
            return Err(SdkError::InternalError("limit must be positive".into()));
        }
        let request = MessagesGetRecentLocationsRequest {
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            limit,
            hash,
        };
        let response: MessagesGetRecentLocationsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETRECENTLOCATIONS, request)
            .await?;
        extract_recent_locations_count(response)
    }

    /// 拉取群会话最近位置消息摘要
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
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            limit,
            hash,
        };
        let response: MessagesGetRecentLocationsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETRECENTLOCATIONS, request)
            .await?;
        extract_recent_locations_summary(response)
    }

    /// 拉取群会话 settings 相关实体数量
    ///
    /// 映射: `messages.getPeerSettings`
    pub async fn get_peer_settings_related_count(&self) -> Result<i32> {
        let request = MessagesGetPeerSettingsRequest {
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
        };
        let response: MessagesGetPeerSettingsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETPEERSETTINGS, request)
            .await?;
        extract_peer_settings_related_count(response)
    }

    /// 拉取群会话 settings 摘要
    ///
    /// 映射: `messages.getPeerSettings`
    pub async fn get_peer_settings_summary(&self) -> Result<PeerSettingsSummary> {
        let request = MessagesGetPeerSettingsRequest {
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
        };
        let response: MessagesGetPeerSettingsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETPEERSETTINGS, request)
            .await?;
        extract_peer_settings_summary(response)
    }

    /// 拉取群会话对话摘要数量
    ///
    /// 映射: `messages.getPeerDialogs`
    pub async fn get_peer_dialogs_count(&self) -> Result<i32> {
        let request = MessagesGetPeerDialogsRequest {
            session_ref: None,
            peers: vec![InputDialogPeer {
                kind: Some(protocol::input_dialog_peer::Kind::InputDialogPeer(
                    InputDialogPeerCtor {
                        peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
                    },
                )),
            }],
        };
        let response: MessagesGetPeerDialogsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETPEERDIALOGS, request)
            .await?;
        extract_peer_dialogs_count(response)
    }

    /// 拉取群会话对话摘要
    ///
    /// 映射: `messages.getPeerDialogs`
    pub async fn get_peer_dialogs_summary(&self) -> Result<Vec<PeerDialogSummary>> {
        let request = MessagesGetPeerDialogsRequest {
            session_ref: None,
            peers: vec![InputDialogPeer {
                kind: Some(protocol::input_dialog_peer::Kind::InputDialogPeer(
                    InputDialogPeerCtor {
                        peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
                    },
                )),
            }],
        };
        let response: MessagesGetPeerDialogsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETPEERDIALOGS, request)
            .await?;
        extract_peer_dialogs_summary(response)
    }

    /// 拉取群会话 dialog filters 数量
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

    /// 拉取群会话 unread marks 数量
    ///
    /// 映射: `messages.getDialogUnreadMarks`
    pub async fn get_dialog_unread_marks_count(&self) -> Result<i32> {
        let response: protocol::MessagesGetDialogUnreadMarksResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETDIALOGUNREADMARKS,
                protocol::MessagesGetDialogUnreadMarksRequest {
                    parent_peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
                },
            )
            .await?;
        extract_dialog_unread_marks_count(response)
    }

    /// 拉取群会话 unread marks 摘要
    ///
    /// 映射: `messages.getDialogUnreadMarks`
    pub async fn get_dialog_unread_marks_summary(&self) -> Result<Vec<DialogUnreadMarkSummary>> {
        let response: protocol::MessagesGetDialogUnreadMarksResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETDIALOGUNREADMARKS,
                protocol::MessagesGetDialogUnreadMarksRequest {
                    parent_peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
                },
            )
            .await?;
        Ok(extract_dialog_unread_marks_summary(response))
    }

    /// 设置群会话 dialog unread 标记
    ///
    /// 映射: `messages.markDialogUnread`
    pub async fn mark_dialog_unread(&self, unread: bool) -> Result<bool> {
        let response: MessagesMarkDialogUnreadResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_MARKDIALOGUNREAD,
                MessagesMarkDialogUnreadRequest {
                    unread: Some(unread),
                    parent_peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
                    peer: Some(input_dialog_peer(input_peer_chat_with_app_id(
                        self.chat_id,
                        self.app_id,
                    ))),
                },
            )
            .await?;
        Ok(response.result)
    }

    /// 拉取群会话保存对话数量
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
                    offset_peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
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

    /// 拉取群会话保存对话摘要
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
                    offset_peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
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

    /// 拉取群会话按 ID 查询保存对话数量
    ///
    /// 映射: `messages.getSavedDialogsByID`
    pub async fn get_saved_dialogs_by_id_count(&self) -> Result<i32> {
        let response: protocol::MessagesGetSavedDialogsByIdResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETSAVEDDIALOGSBYID,
                protocol::MessagesGetSavedDialogsByIdRequest {
                    parent_peer: None,
                    ids: vec![input_peer_chat_with_app_id(self.chat_id, self.app_id)],
                },
            )
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogsByID result".into())
        })?;
        extract_saved_dialogs_count(result)
    }

    /// 拉取群会话按 ID 查询保存对话摘要
    ///
    /// 映射: `messages.getSavedDialogsByID`
    pub async fn get_saved_dialogs_by_id_summary(&self) -> Result<Vec<SavedDialogSummary>> {
        let response: protocol::MessagesGetSavedDialogsByIdResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_GETSAVEDDIALOGSBYID,
                protocol::MessagesGetSavedDialogsByIdRequest {
                    parent_peer: None,
                    ids: vec![input_peer_chat_with_app_id(self.chat_id, self.app_id)],
                },
            )
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogsByID result".into())
        })?;
        Ok(extract_saved_dialogs_summary(result))
    }

    /// 拉取群会话置顶保存对话数量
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

    /// 设置群会话保存对话置顶状态
    ///
    /// 映射: `messages.toggleSavedDialogPin`
    pub async fn toggle_saved_dialog_pin(&self, pinned: bool) -> Result<bool> {
        let response: protocol::MessagesToggleSavedDialogPinResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_TOGGLESAVEDDIALOGPIN,
                protocol::MessagesToggleSavedDialogPinRequest {
                    pinned: Some(pinned),
                    peer: Some(input_dialog_peer(input_peer_chat_with_app_id(
                        self.chat_id,
                        self.app_id,
                    ))),
                },
            )
            .await?;
        Ok(response.result)
    }

    /// 重排群会话保存对话置顶顺序（当前会话）
    ///
    /// 映射: `messages.reorderPinnedSavedDialogs`
    pub async fn reorder_pinned_saved_dialogs(&self, force: bool) -> Result<bool> {
        let response: protocol::MessagesReorderPinnedSavedDialogsResponse = self
            .send_uk_request_with_response(
                API_METHOD_MESSAGES_REORDERPINNEDSAVEDDIALOGS,
                protocol::MessagesReorderPinnedSavedDialogsRequest {
                    force: Some(force),
                    order: vec![input_dialog_peer(input_peer_chat_with_app_id(
                        self.chat_id,
                        self.app_id,
                    ))],
                },
            )
            .await?;
        Ok(response.result)
    }

    /// 拉取群消息讨论摘要（单条消息）
    ///
    /// 映射: `messages.getDiscussionMessage`
    pub async fn get_discussion_unread_count(&self, msg_id: i64) -> Result<i32> {
        if msg_id <= 0 {
            return Err(SdkError::InternalError("msg_id must be positive".into()));
        }
        let request = MessagesGetDiscussionMessageRequest {
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            msg_id: checked_i32(msg_id, "msg_id")?,
        };
        let response: MessagesGetDiscussionMessageResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETDISCUSSIONMESSAGE, request)
            .await?;
        extract_discussion_unread_count(response)
    }

    /// 拉取群消息讨论详情摘要（单条消息）
    ///
    /// 映射: `messages.getDiscussionMessage`
    pub async fn get_discussion_summary(&self, msg_id: i64) -> Result<DiscussionSummary> {
        if msg_id <= 0 {
            return Err(SdkError::InternalError("msg_id must be positive".into()));
        }
        let request = MessagesGetDiscussionMessageRequest {
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            msg_id: checked_i32(msg_id, "msg_id")?,
        };
        let response: MessagesGetDiscussionMessageResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_GETDISCUSSIONMESSAGE, request)
            .await?;
        extract_discussion_summary(response)
    }

    /// 标记群消息讨论已读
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
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            msg_id: checked_i32(msg_id, "msg_id")?,
            read_max_id: checked_i32(read_max_id, "read_max_id")?,
        };
        let response: MessagesReadDiscussionResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_READDISCUSSION, request)
            .await?;
        Ok(response.result)
    }

    /// 标记群会话提及已读
    ///
    /// 映射: `messages.readMentions`
    pub async fn read_mentions(&self, top_msg_id: Option<i32>) -> Result<i32> {
        let request = MessagesReadMentionsRequest {
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            top_msg_id,
        };
        let response: MessagesReadMentionsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_READMENTIONS, request)
            .await?;
        extract_read_mentions_pts(response)
    }

    /// 发送多媒体消息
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
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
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

    /// 对群消息发送表态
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
            chat_id = self.chat_id,
            message_id,
            reaction_count = emojis.len(),
            "sending reaction in group"
        );
        let request = MessagesSendReactionRequest {
            big: big.then_some(true),
            add_to_recent: add_to_recent.then_some(true),
            peer: Some(input_peer_chat_with_app_id(self.chat_id, self.app_id)),
            msg_id: checked_i32(message_id, "message_id")?,
            reaction: build_emoji_reactions(emojis)?,
        };
        self.send_uk_request(UK_METHOD_MESSAGES_SENDREACTION, request)
            .await?;
        Ok(())
    }

    /// 是否需要迁移到 Channel（人数 > 200）
    pub fn should_migrate_to_channel(&self) -> bool {
        self.participant_count > 200
    }
}

// ============================================================================
// ChannelSession (频道/超大群)
// ============================================================================

/// 慢速模式配置
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SlowMode {
    Off,
    Seconds10,
    Seconds30,
    Seconds60,
    Minutes5,
    Minutes15,
    Hour1,
}

impl SlowMode {
    pub fn to_seconds(&self) -> i32 {
        match self {
            Self::Off => 0,
            Self::Seconds10 => 10,
            Self::Seconds30 => 30,
            Self::Seconds60 => 60,
            Self::Minutes5 => 300,
            Self::Minutes15 => 900,
            Self::Hour1 => 3600,
        }
    }

    pub fn from_seconds(s: i32) -> Self {
        match s {
            0 => Self::Off,
            10 => Self::Seconds10,
            30 => Self::Seconds30,
            60 => Self::Seconds60,
            300 => Self::Minutes5,
            900 => Self::Minutes15,
            3600 => Self::Hour1,
            _ => Self::Off,
        }
    }
}
