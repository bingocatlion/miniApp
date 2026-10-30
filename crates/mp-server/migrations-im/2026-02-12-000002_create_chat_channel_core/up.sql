CREATE TABLE IF NOT EXISTS chats (
    id BIGSERIAL PRIMARY KEY,
    title VARCHAR(255) NOT NULL,
    chat_type VARCHAR(32) NOT NULL DEFAULT 'private',
    photo_id VARCHAR(255),
    about TEXT,
    creator_id BIGINT NOT NULL,
    participant_count INTEGER NOT NULL DEFAULT 0,
    max_participants INTEGER NOT NULL DEFAULT 200,
    admin_rights_default BIGINT NOT NULL DEFAULT 0,
    banned_rights_default BIGINT NOT NULL DEFAULT 0,
    pts BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_chats_creator_id ON chats (creator_id);
CREATE INDEX IF NOT EXISTS idx_chats_deleted_at ON chats (deleted_at);

CREATE TABLE IF NOT EXISTS chat_participants (
    chat_id BIGINT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    user_id BIGINT NOT NULL,
    role VARCHAR(32) NOT NULL DEFAULT 'member',
    admin_rights BIGINT NOT NULL DEFAULT 0,
    banned_rights BIGINT NOT NULL DEFAULT 0,
    inviter_id BIGINT,
    joined_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (chat_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_chat_participants_user_id ON chat_participants (user_id);
CREATE INDEX IF NOT EXISTS idx_chat_participants_role ON chat_participants (role);

CREATE TABLE IF NOT EXISTS channels (
    id BIGSERIAL PRIMARY KEY,
    title VARCHAR(255) NOT NULL,
    channel_type VARCHAR(32) NOT NULL,
    username VARCHAR(64),
    photo_id VARCHAR(255),
    about TEXT,
    creator_id BIGINT NOT NULL,
    participant_count INTEGER NOT NULL DEFAULT 0,
    pts BIGINT NOT NULL DEFAULT 0,
    slowmode_seconds INTEGER NOT NULL DEFAULT 0,
    forum_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    antispam_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    join_request_required BOOLEAN NOT NULL DEFAULT FALSE,
    invite_link VARCHAR(255),
    admin_rights_default BIGINT NOT NULL DEFAULT 0,
    banned_rights_default BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_channels_username_active
    ON channels (LOWER(username))
    WHERE username IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_channels_creator_id ON channels (creator_id);
CREATE INDEX IF NOT EXISTS idx_channels_deleted_at ON channels (deleted_at);
CREATE INDEX IF NOT EXISTS idx_channels_forum_enabled ON channels (forum_enabled);

CREATE TABLE IF NOT EXISTS channel_participants (
    channel_id BIGINT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    user_id BIGINT NOT NULL,
    role VARCHAR(32) NOT NULL DEFAULT 'subscriber',
    admin_rights BIGINT NOT NULL DEFAULT 0,
    banned_rights BIGINT NOT NULL DEFAULT 0,
    inviter_id BIGINT,
    joined_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    banned_until TIMESTAMPTZ,
    PRIMARY KEY (channel_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_channel_participants_user_id ON channel_participants (user_id);
CREATE INDEX IF NOT EXISTS idx_channel_participants_role ON channel_participants (role);

CREATE TABLE IF NOT EXISTS forum_topics (
    id BIGSERIAL PRIMARY KEY,
    channel_id BIGINT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    title VARCHAR(255) NOT NULL,
    icon_color INTEGER,
    icon_emoji_id BIGINT,
    creator_id BIGINT NOT NULL,
    pinned BOOLEAN NOT NULL DEFAULT FALSE,
    closed BOOLEAN NOT NULL DEFAULT FALSE,
    message_count BIGINT NOT NULL DEFAULT 0,
    last_message_id BIGINT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_forum_topics_channel_id ON forum_topics (channel_id);
CREATE INDEX IF NOT EXISTS idx_forum_topics_channel_order ON forum_topics (channel_id, id);
