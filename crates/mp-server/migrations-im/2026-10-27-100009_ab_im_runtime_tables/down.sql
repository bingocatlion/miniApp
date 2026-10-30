-- f2 task 2.6 (ADR-0001): P2P table statements removed from the upstream test chain; the tenant-scoped P2P tables come with the ab_im_p2p migration (f5 task 7.1).
-- Reverts 2026-10-27-100009_ab_im_runtime_tables.
DROP INDEX IF EXISTS ab_im.idx_cleanup_tasks_shard_status;
ALTER TABLE ab_im.cleanup_tasks DROP COLUMN IF EXISTS shard_id, DROP COLUMN IF EXISTS parameters, DROP COLUMN IF EXISTS scheduled_at,
  DROP COLUMN IF EXISTS started_at, DROP COLUMN IF EXISTS completed_at, DROP COLUMN IF EXISTS error_message;
ALTER TABLE ab_im.seq_counters DROP COLUMN IF EXISTS deleted_value, DROP COLUMN IF EXISTS confirmed_value;
ALTER TABLE ab_im.qts_counters DROP COLUMN IF EXISTS deleted_value, DROP COLUMN IF EXISTS confirmed_value;
ALTER TABLE ab_im.pts_counters DROP COLUMN IF EXISTS deleted_value, DROP COLUMN IF EXISTS confirmed_value;
DROP TRIGGER IF EXISTS tg_updates_dead_letters_tenant ON ab_im.updates_dead_letters;
DROP INDEX IF EXISTS ab_im.idx_updates_dead_letters_due;
ALTER TABLE ab_im.updates_dead_letters DROP CONSTRAINT IF EXISTS ck_updates_dead_letters_status,
  DROP COLUMN IF EXISTS app_id, DROP COLUMN IF EXISTS status, DROP COLUMN IF EXISTS attempt_count, DROP COLUMN IF EXISTS last_attempt_at,
  DROP COLUMN IF EXISTS next_retry_at, DROP COLUMN IF EXISTS resolved_at, DROP COLUMN IF EXISTS last_error, DROP COLUMN IF EXISTS claim_status,
  DROP COLUMN IF EXISTS watermark_may_have_advanced, DROP COLUMN IF EXISTS delivery_seq_may_have_advanced,
  DROP COLUMN IF EXISTS replayed_from_event_id, DROP COLUMN IF EXISTS tenant_id;
DROP TABLE IF EXISTS ab_im.randoms;
DROP TABLE IF EXISTS ab_im.device_records;
DROP TABLE IF EXISTS ab_im.device_ids;
