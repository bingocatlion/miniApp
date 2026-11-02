-- SDK Updates 初始 Schema (v001)
-- 对应需求文档 §3.2.1 ~ §3.2.28

-- 数据库迁移版本表
CREATE TABLE IF NOT EXISTS schema_migrations (
    version     INTEGER PRIMARY KEY,
    description TEXT NOT NULL,
    applied_at  INTEGER NOT NULL DEFAULT 0
);

-- Updates 状态（单行表）
CREATE TABLE IF NOT EXISTS updates_state (
    id          INTEGER PRIMARY KEY CHECK (id = 1),
    pts         INTEGER NOT NULL DEFAULT 0,
    qts         INTEGER NOT NULL DEFAULT 0,
    date        INTEGER NOT NULL DEFAULT 0,
    seq         INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL DEFAULT 0
);

-- 频道/超级群 PTS 状态
CREATE TABLE IF NOT EXISTS channel_pts_state (
    channel_id  INTEGER PRIMARY KEY,
    pts         INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL DEFAULT 0
);

-- 用户缓存
CREATE TABLE IF NOT EXISTS users (
    user_id         INTEGER PRIMARY KEY,
    access_hash     INTEGER NOT NULL DEFAULT 0,
    first_name      TEXT NOT NULL DEFAULT '',
    last_name       TEXT NOT NULL DEFAULT '',
    username        TEXT,
    phone           TEXT,
    photo_id        INTEGER,
    photo_stripped  BLOB,
    status_type     INTEGER NOT NULL DEFAULT 0,
    status_expires  INTEGER,
    is_bot          INTEGER NOT NULL DEFAULT 0,
    is_verified     INTEGER NOT NULL DEFAULT 0,
    is_premium      INTEGER NOT NULL DEFAULT 0,
    is_scam         INTEGER NOT NULL DEFAULT 0,
    is_fake         INTEGER NOT NULL DEFAULT 0,
    is_deleted      INTEGER NOT NULL DEFAULT 0,
    is_restricted   INTEGER NOT NULL DEFAULT 0,
    restriction_reason TEXT,
    raw_data        BLOB,
    updated_at      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_users_username ON users(username);
CREATE INDEX IF NOT EXISTS idx_users_phone ON users(phone);

-- 用户完整资料
CREATE TABLE IF NOT EXISTS user_full (
    user_id           INTEGER PRIMARY KEY,
    about             TEXT,
    common_chats_count INTEGER NOT NULL DEFAULT 0,
    pinned_msg_id     INTEGER,
    ttl_period        INTEGER,
    raw_data          BLOB,
    updated_at        INTEGER NOT NULL DEFAULT 0
);

-- 消息表
CREATE TABLE IF NOT EXISTS messages (
    message_id        INTEGER NOT NULL,
    peer_type         INTEGER NOT NULL,
    peer_id           INTEGER NOT NULL,
    from_id_type      INTEGER NOT NULL DEFAULT 0,
    from_id           INTEGER NOT NULL DEFAULT 0,
    date              INTEGER NOT NULL,
    message_text      TEXT,
    media_type        INTEGER DEFAULT 0,
    media_data        BLOB,
    reply_to_msg_id   INTEGER,
    reply_to_peer_id  INTEGER,
    reply_to_type     INTEGER,
    fwd_from_data     BLOB,
    entities_data     BLOB,
    reply_markup_data BLOB,
    is_outgoing       INTEGER NOT NULL DEFAULT 0,
    is_mentioned      INTEGER NOT NULL DEFAULT 0,
    is_media_unread   INTEGER NOT NULL DEFAULT 0,
    is_silent         INTEGER NOT NULL DEFAULT 0,
    is_post           INTEGER NOT NULL DEFAULT 0,
    is_pinned         INTEGER NOT NULL DEFAULT 0,
    is_e2e            INTEGER NOT NULL DEFAULT 0,
    is_pending        INTEGER NOT NULL DEFAULT 0,
    is_service        INTEGER NOT NULL DEFAULT 0,
    edit_date         INTEGER,
    views             INTEGER,
    forwards          INTEGER,
    grouped_id        INTEGER,
    post_author       TEXT,
    via_bot_id        INTEGER,
    ttl_period        INTEGER,
    reactions_data    BLOB,
    replies_data      BLOB,
    action_type       INTEGER,
    action_data       BLOB,
    local_request_id  INTEGER,
    raw_data          BLOB,
    created_at        INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (peer_type, peer_id, message_id)
);
CREATE INDEX IF NOT EXISTS idx_messages_date ON messages(peer_type, peer_id, date DESC);
CREATE INDEX IF NOT EXISTS idx_messages_id ON messages(message_id);
CREATE INDEX IF NOT EXISTS idx_messages_e2e ON messages(is_e2e) WHERE is_e2e = 1;
CREATE INDEX IF NOT EXISTS idx_messages_pending ON messages(is_pending) WHERE is_pending = 1;
CREATE INDEX IF NOT EXISTS idx_messages_grouped ON messages(grouped_id) WHERE grouped_id IS NOT NULL;

-- 会话表
CREATE TABLE IF NOT EXISTS dialogs (
    peer_type         INTEGER NOT NULL,
    peer_id           INTEGER NOT NULL,
    top_message       INTEGER NOT NULL DEFAULT 0,
    read_inbox_max    INTEGER NOT NULL DEFAULT 0,
    read_outbox_max   INTEGER NOT NULL DEFAULT 0,
    unread_count      INTEGER NOT NULL DEFAULT 0,
    unread_mentions   INTEGER NOT NULL DEFAULT 0,
    unread_reactions  INTEGER NOT NULL DEFAULT 0,
    pts               INTEGER NOT NULL DEFAULT 0,
    folder_id         INTEGER NOT NULL DEFAULT 0,
    ttl_period        INTEGER,
    has_draft         INTEGER NOT NULL DEFAULT 0,
    pinned_order      INTEGER NOT NULL DEFAULT 0,
    is_pinned         INTEGER NOT NULL DEFAULT 0,
    is_unread_mark    INTEGER NOT NULL DEFAULT 0,
    notify_mute_until INTEGER,
    notify_settings   BLOB,
    updated_at        INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (peer_type, peer_id)
);
CREATE INDEX IF NOT EXISTS idx_dialogs_folder ON dialogs(folder_id, pinned_order DESC, updated_at DESC);

-- 联系人
CREATE TABLE IF NOT EXISTS contacts (
    user_id         INTEGER PRIMARY KEY,
    is_mutual       INTEGER NOT NULL DEFAULT 0,
    is_close_friend INTEGER NOT NULL DEFAULT 0,
    added_at        INTEGER NOT NULL DEFAULT 0
);

-- 普通群组
CREATE TABLE IF NOT EXISTS chats (
    chat_id             INTEGER PRIMARY KEY,
    title               TEXT NOT NULL DEFAULT '',
    photo_id            INTEGER,
    photo_stripped      BLOB,
    participants_count  INTEGER NOT NULL DEFAULT 0,
    date                INTEGER NOT NULL DEFAULT 0,
    version             INTEGER NOT NULL DEFAULT 0,
    is_creator          INTEGER NOT NULL DEFAULT 0,
    is_left             INTEGER NOT NULL DEFAULT 0,
    is_deactivated      INTEGER NOT NULL DEFAULT 0,
    admin_rights        INTEGER NOT NULL DEFAULT 0,
    default_banned_rights INTEGER NOT NULL DEFAULT 0,
    raw_data            BLOB,
    updated_at          INTEGER NOT NULL DEFAULT 0
);

-- 频道/超级群
CREATE TABLE IF NOT EXISTS channels (
    channel_id          INTEGER PRIMARY KEY,
    access_hash         INTEGER NOT NULL DEFAULT 0,
    title               TEXT NOT NULL DEFAULT '',
    username            TEXT,
    photo_id            INTEGER,
    photo_stripped      BLOB,
    date                INTEGER NOT NULL DEFAULT 0,
    participants_count  INTEGER,
    is_broadcast        INTEGER NOT NULL DEFAULT 0,
    is_megagroup        INTEGER NOT NULL DEFAULT 0,
    is_gigagroup        INTEGER NOT NULL DEFAULT 0,
    is_forum            INTEGER NOT NULL DEFAULT 0,
    is_creator          INTEGER NOT NULL DEFAULT 0,
    is_left             INTEGER NOT NULL DEFAULT 0,
    is_verified         INTEGER NOT NULL DEFAULT 0,
    is_restricted       INTEGER NOT NULL DEFAULT 0,
    admin_rights        INTEGER NOT NULL DEFAULT 0,
    banned_rights       INTEGER NOT NULL DEFAULT 0,
    default_banned_rights INTEGER NOT NULL DEFAULT 0,
    raw_data            BLOB,
    updated_at          INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_channels_username ON channels(username);

-- 群成员
CREATE TABLE IF NOT EXISTS chat_members (
    chat_id     INTEGER NOT NULL,
    user_id     INTEGER NOT NULL,
    role        INTEGER NOT NULL DEFAULT 0,
    inviter_id  INTEGER,
    date        INTEGER NOT NULL DEFAULT 0,
    raw_data    BLOB,
    PRIMARY KEY (chat_id, user_id)
);

-- 频道成员
CREATE TABLE IF NOT EXISTS channel_members (
    channel_id    INTEGER NOT NULL,
    user_id       INTEGER NOT NULL,
    role          INTEGER NOT NULL DEFAULT 0,
    date          INTEGER NOT NULL DEFAULT 0,
    admin_rights  INTEGER NOT NULL DEFAULT 0,
    banned_rights INTEGER NOT NULL DEFAULT 0,
    rank          TEXT,
    raw_data      BLOB,
    PRIMARY KEY (channel_id, user_id)
);

-- 消息空洞
CREATE TABLE IF NOT EXISTS messages_holes (
    peer_type   INTEGER NOT NULL,
    peer_id     INTEGER NOT NULL,
    hole_start  INTEGER NOT NULL,
    hole_end    INTEGER NOT NULL,
    PRIMARY KEY (peer_type, peer_id, hole_start)
);
CREATE INDEX IF NOT EXISTS idx_msg_holes_peer ON messages_holes(peer_type, peer_id);

-- 媒体空洞
CREATE TABLE IF NOT EXISTS media_holes (
    peer_type   INTEGER NOT NULL,
    peer_id     INTEGER NOT NULL,
    media_type  INTEGER NOT NULL,
    hole_start  INTEGER NOT NULL,
    hole_end    INTEGER NOT NULL,
    PRIMARY KEY (peer_type, peer_id, media_type, hole_start, hole_end)
);

-- 话题空洞
CREATE TABLE IF NOT EXISTS topic_holes (
    channel_id  INTEGER NOT NULL,
    topic_id    INTEGER NOT NULL,
    hole_start  INTEGER NOT NULL,
    hole_end    INTEGER NOT NULL,
    PRIMARY KEY (channel_id, topic_id, hole_start, hole_end)
);

-- 端加密会话
CREATE TABLE IF NOT EXISTS secret_chats (
    chat_id         INTEGER PRIMARY KEY,
    access_hash     INTEGER NOT NULL DEFAULT 0,
    user_id         INTEGER NOT NULL,
    state           INTEGER NOT NULL DEFAULT 0,
    date            INTEGER NOT NULL DEFAULT 0,
    key_fingerprint INTEGER NOT NULL DEFAULT 0,
    encryption_key  BLOB,
    ttl_seconds     INTEGER NOT NULL DEFAULT 0,
    in_seq_no       INTEGER NOT NULL DEFAULT 0,
    out_seq_no      INTEGER NOT NULL DEFAULT 0,
    raw_data        BLOB,
    updated_at      INTEGER NOT NULL DEFAULT 0
);

-- 持久化请求队列
CREATE TABLE IF NOT EXISTS pending_requests (
    local_request_id  INTEGER PRIMARY KEY AUTOINCREMENT,
    method_id         INTEGER NOT NULL,
    method_name       TEXT NOT NULL,
    params_data       BLOB NOT NULL,
    created_at        INTEGER NOT NULL,
    retry_count       INTEGER NOT NULL DEFAULT 0,
    max_retries       INTEGER NOT NULL DEFAULT 3,
    status            INTEGER NOT NULL DEFAULT 0,
    last_error        TEXT,
    depends_on        INTEGER,
    priority          INTEGER NOT NULL DEFAULT 100,
    extra_data        TEXT
);
CREATE INDEX IF NOT EXISTS idx_pending_status ON pending_requests(status, priority DESC, created_at ASC);

-- 待处理更新队列
CREATE TABLE IF NOT EXISTS pending_updates (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    update_type     TEXT NOT NULL,
    sequence_value  INTEGER NOT NULL,
    channel_id      INTEGER,
    raw_data        BLOB NOT NULL,
    received_at     INTEGER NOT NULL DEFAULT 0,
    expires_at      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_pending_type_seq ON pending_updates(update_type, sequence_value);

-- 草稿消息
CREATE TABLE IF NOT EXISTS draft_messages (
    peer_type       INTEGER NOT NULL,
    peer_id         INTEGER NOT NULL,
    message         TEXT,
    date            INTEGER NOT NULL DEFAULT 0,
    reply_to_msg_id INTEGER,
    entities_data   BLOB,
    raw_data        BLOB,
    PRIMARY KEY (peer_type, peer_id)
);

-- 黑名单
CREATE TABLE IF NOT EXISTS blocked_peers (
    peer_type   INTEGER NOT NULL,
    peer_id     INTEGER NOT NULL,
    date        INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (peer_type, peer_id)
);

-- 论坛话题
CREATE TABLE IF NOT EXISTS forum_topics (
    channel_id    INTEGER NOT NULL,
    topic_id      INTEGER NOT NULL,
    title         TEXT NOT NULL DEFAULT '',
    top_message   INTEGER NOT NULL DEFAULT 0,
    unread_count  INTEGER NOT NULL DEFAULT 0,
    date          INTEGER NOT NULL DEFAULT 0,
    is_pinned     INTEGER NOT NULL DEFAULT 0,
    is_closed     INTEGER NOT NULL DEFAULT 0,
    raw_data      BLOB,
    updated_at    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (channel_id, topic_id)
);
