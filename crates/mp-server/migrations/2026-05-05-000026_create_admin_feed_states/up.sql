CREATE TABLE IF NOT EXISTS admin_feed_post_states (
    feed_id     VARCHAR(256) PRIMARY KEY,
    tenant_id   TEXT NOT NULL,
    status      VARCHAR(32) NOT NULL,
    reason      TEXT,
    reviewer_id BIGINT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_admin_feed_post_states_tenant
    ON admin_feed_post_states (tenant_id, status);

CREATE TABLE IF NOT EXISTS admin_feed_comment_states (
    comment_id   VARCHAR(256) PRIMARY KEY,
    feed_id      VARCHAR(256) NOT NULL,
    tenant_id    TEXT NOT NULL,
    status       VARCHAR(32) NOT NULL,
    reason       TEXT,
    moderator_id BIGINT NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_admin_feed_comment_states_feed
    ON admin_feed_comment_states (feed_id, status);

CREATE INDEX IF NOT EXISTS idx_admin_feed_comment_states_tenant
    ON admin_feed_comment_states (tenant_id, status);
