CREATE TABLE IF NOT EXISTS authorization_policy_event_outbox (
    event_id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    policy_version BIGINT NOT NULL CHECK (policy_version > 0),
    status TEXT NOT NULL CHECK (status IN ('pending', 'leased', 'delivered')),
    retry_count INTEGER NOT NULL DEFAULT 0 CHECK (retry_count >= 0),
    next_attempt_at_ms BIGINT NOT NULL,
    lease_owner TEXT,
    lease_token UUID,
    lease_expires_at_ms BIGINT,
    last_error TEXT,
    delivered_at_ms BIGINT,
    UNIQUE (tenant_id, app_id, user_id, policy_version)
);

CREATE INDEX IF NOT EXISTS idx_authorization_policy_event_outbox_due
    ON authorization_policy_event_outbox (status, next_attempt_at_ms, lease_expires_at_ms);
