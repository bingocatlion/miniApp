CREATE TABLE IF NOT EXISTS moderation_report_outbox (
    event_id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    report_id BIGINT NOT NULL,
    event_kind VARCHAR(64) NOT NULL,
    target_type VARCHAR(64) NOT NULL,
    target_id VARCHAR(255),
    report_status VARCHAR(32) NOT NULL,
    status VARCHAR(32) NOT NULL,
    retry_count INTEGER NOT NULL DEFAULT 0,
    next_attempt_at_ms BIGINT NOT NULL,
    lease_owner VARCHAR(255),
    lease_token UUID,
    lease_expires_at_ms BIGINT,
    last_error TEXT,
    created_at_ms BIGINT NOT NULL,
    delivered_at_ms BIGINT,
    CONSTRAINT uq_moderation_report_outbox_event
        UNIQUE (tenant_id, app_id, report_id, event_kind)
);

CREATE INDEX IF NOT EXISTS idx_moderation_report_outbox_due
    ON moderation_report_outbox (status, next_attempt_at_ms, lease_expires_at_ms);
