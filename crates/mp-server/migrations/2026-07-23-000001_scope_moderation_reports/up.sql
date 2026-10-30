ALTER TABLE moderation_reports
    ADD COLUMN IF NOT EXISTS app_id BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS idempotency_key VARCHAR(64) NOT NULL DEFAULT '';

ALTER TABLE moderation_reports
    ALTER COLUMN reporter_user_id SET NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS uq_moderation_reports_idempotency
    ON moderation_reports (tenant_id, app_id, reporter_user_id, idempotency_key);
CREATE INDEX IF NOT EXISTS idx_moderation_reports_scope_created
    ON moderation_reports (tenant_id, app_id, created_at DESC, id DESC);
