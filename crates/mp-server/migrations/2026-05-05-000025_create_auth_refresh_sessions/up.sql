CREATE TABLE IF NOT EXISTS auth_refresh_sessions (
    token_hash  VARCHAR(128) PRIMARY KEY,
    tenant_id   UUID NOT NULL,
    app_id      BIGINT NOT NULL,
    user_id     BIGINT NOT NULL,
    device_id   BIGINT NOT NULL,
    protocol_session_id BIGINT NOT NULL,
    auth_session_id UUID NOT NULL,
    token_prefix VARCHAR(32) NOT NULL,
    client_ip   VARCHAR(128),
    user_agent  TEXT,
    platform_id VARCHAR(128),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at  TIMESTAMPTZ NOT NULL,
    revoked_at  TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_auth_refresh_sessions_tenant_user
    ON auth_refresh_sessions (tenant_id, user_id);

CREATE INDEX IF NOT EXISTS idx_auth_refresh_sessions_last_seen
    ON auth_refresh_sessions (last_seen_at DESC);

CREATE INDEX IF NOT EXISTS idx_auth_refresh_sessions_active
    ON auth_refresh_sessions (expires_at, revoked_at);

CREATE UNIQUE INDEX IF NOT EXISTS idx_auth_refresh_sessions_app_auth
    ON auth_refresh_sessions (app_id, auth_session_id);

CREATE INDEX IF NOT EXISTS idx_auth_refresh_sessions_scope
    ON auth_refresh_sessions (
        tenant_id,
        app_id,
        user_id,
        device_id,
        protocol_session_id,
        auth_session_id
    );
