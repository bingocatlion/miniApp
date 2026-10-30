CREATE TABLE IF NOT EXISTS auth_session_outbox (
    event_id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    device_id BIGINT NOT NULL,
    protocol_session_id BIGINT NOT NULL,
    auth_session_id UUID NOT NULL,
    event_kind VARCHAR(64) NOT NULL,
    payload_reason TEXT NOT NULL CHECK (
        position('method_id' in lower(payload_reason)) = 0
        AND position('apimethodid' in lower(payload_reason)) = 0
    ),
    status VARCHAR(32) NOT NULL,
    retry_count INTEGER NOT NULL DEFAULT 0,
    next_attempt_at_ms BIGINT NOT NULL,
    lease_owner VARCHAR(255),
    lease_token UUID,
    lease_expires_at_ms BIGINT,
    last_error TEXT CHECK (length(last_error) <= 1024),
    created_at_ms BIGINT NOT NULL,
    delivered_at_ms BIGINT,
    CONSTRAINT uq_auth_session_outbox_event_kind
        UNIQUE (app_id, auth_session_id, event_kind)
);

CREATE INDEX IF NOT EXISTS idx_auth_session_outbox_due
    ON auth_session_outbox (status, next_attempt_at_ms, lease_expires_at_ms);

CREATE INDEX IF NOT EXISTS idx_auth_session_outbox_app_auth
    ON auth_session_outbox (app_id, auth_session_id);
