DROP INDEX IF EXISTS idx_moderation_reports_scope_created;
DROP INDEX IF EXISTS uq_moderation_reports_idempotency;
ALTER TABLE moderation_reports
    DROP COLUMN IF EXISTS idempotency_key,
    DROP COLUMN IF EXISTS app_id;
