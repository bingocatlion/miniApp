-- Formalize the Feed management entity table used by the commercial admin plane.
CREATE TABLE IF NOT EXISTS admin_feed_posts (
    feed_id     VARCHAR(256) PRIMARY KEY,
    tenant_id   TEXT NOT NULL,
    app_id      BIGINT NOT NULL,
    author_id   BIGINT NOT NULL,
    title       TEXT,
    text        TEXT NOT NULL,
    visibility  VARCHAR(32) NOT NULL,
    status      VARCHAR(32) NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_admin_feed_posts_tenant_app
    ON admin_feed_posts (tenant_id, app_id);

CREATE INDEX IF NOT EXISTS idx_admin_feed_posts_author
    ON admin_feed_posts (app_id, author_id);

CREATE INDEX IF NOT EXISTS idx_admin_feed_posts_status
    ON admin_feed_posts (status, updated_at);
