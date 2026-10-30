-- Formalize commercial admin runtime tables that were previously created by
-- defensive runtime DDL or init-only scripts.

CREATE TABLE IF NOT EXISTS billing_quotas (
    app_id BIGINT PRIMARY KEY,
    message_per_minute BIGINT NOT NULL DEFAULT 0,
    upload_bytes_per_day BIGINT NOT NULL DEFAULT 0,
    supergroup_total BIGINT NOT NULL DEFAULT 0,
    disabled_features TEXT NOT NULL DEFAULT '[]',
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS admin_bot_accounts (
    id BIGSERIAL PRIMARY KEY,
    username VARCHAR(128) NOT NULL,
    display_name TEXT,
    tenant_id TEXT NOT NULL,
    active BOOLEAN NOT NULL DEFAULT TRUE,
    capabilities TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (tenant_id, username)
);
CREATE INDEX IF NOT EXISTS idx_admin_bot_accounts_tenant_active
    ON admin_bot_accounts (tenant_id, active);

CREATE TABLE IF NOT EXISTS feed_message_refs (
    channel_id BIGINT NOT NULL,
    message_id BIGINT NOT NULL,
    feed_id TEXT NOT NULL,
    source_channel_id BIGINT,
    source_message_id BIGINT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (channel_id, message_id)
);
CREATE INDEX IF NOT EXISTS idx_feed_message_refs_feed_updated
    ON feed_message_refs (feed_id, updated_at);

CREATE TABLE IF NOT EXISTS feed_item_favorites (
    feed_id TEXT NOT NULL,
    user_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (feed_id, user_id)
);

CREATE TABLE IF NOT EXISTS feed_item_shares (
    share_id BIGSERIAL PRIMARY KEY,
    feed_id TEXT NOT NULL,
    user_id BIGINT NOT NULL,
    target TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_feed_item_shares_feed
    ON feed_item_shares (feed_id);

CREATE TABLE IF NOT EXISTS feed_author_follows (
    author_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (author_id, user_id)
);

CREATE TABLE IF NOT EXISTS updates_dead_letters (
    id TEXT PRIMARY KEY,
    event_payload TEXT NOT NULL,
    retry_count BIGINT NOT NULL,
    reason TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_updates_dead_letters_created_at
    ON updates_dead_letters (created_at);
