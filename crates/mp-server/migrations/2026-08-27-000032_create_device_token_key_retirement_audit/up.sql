CREATE TABLE IF NOT EXISTS device_token_key_retirement_audit (
    event_id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    key_version BIGINT NOT NULL,
    reference_count BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL,
    CHECK (app_id > 0),
    CHECK (key_version > 0),
    CHECK (reference_count = 0)
);

CREATE INDEX IF NOT EXISTS idx_device_token_key_retirement_audit_scope
    ON device_token_key_retirement_audit (tenant_id, app_id, key_version, created_at);
