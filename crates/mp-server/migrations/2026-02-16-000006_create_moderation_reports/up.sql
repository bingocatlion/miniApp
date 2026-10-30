CREATE TABLE IF NOT EXISTS moderation_reports (
    id BIGSERIAL PRIMARY KEY,
    tenant_id UUID NOT NULL,
    reporter_user_id BIGINT,
    target_type VARCHAR(64) NOT NULL,
    target_id VARCHAR(255),
    reason TEXT,
    details JSONB,
    status VARCHAR(32) NOT NULL DEFAULT 'open',
    reviewed_by VARCHAR(64),
    review_reason TEXT,
    reviewed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_moderation_reports_tenant_created
    ON moderation_reports (tenant_id, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_moderation_reports_tenant_status
    ON moderation_reports (tenant_id, status);
CREATE INDEX IF NOT EXISTS idx_moderation_reports_tenant_target
    ON moderation_reports (tenant_id, target_type, target_id);
CREATE INDEX IF NOT EXISTS idx_moderation_reports_tenant_reporter
    ON moderation_reports (tenant_id, reporter_user_id);
