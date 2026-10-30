-- Rollback four-layer delivery metadata from PostgreSQL updates tables.

DROP INDEX IF EXISTS uq_external_push_failures_scope;
DROP INDEX IF EXISTS idx_external_push_failures_due;
DROP TABLE IF EXISTS external_push_failures;

DROP INDEX IF EXISTS idx_event_dedup_expires_at;
DROP TABLE IF EXISTS event_dedup;

DROP INDEX IF EXISTS idx_delivery_msg_id_map_expires_at;
DROP TABLE IF EXISTS delivery_msg_id_map;

DROP INDEX IF EXISTS idx_delivery_seq_shard;
DROP TABLE IF EXISTS delivery_seq_counters;

DROP INDEX IF EXISTS idx_account_seq_shard;
DROP TABLE IF EXISTS account_seq_counters;

ALTER TABLE seq_queue
    DROP COLUMN IF EXISTS event_id,
    DROP COLUMN IF EXISTS delivery_seq,
    DROP COLUMN IF EXISTS account_seq,
    DROP COLUMN IF EXISTS target_device_id,
    DROP COLUMN IF EXISTS qts_count,
    DROP COLUMN IF EXISTS pts_count;

ALTER TABLE channel_pts_messages
    DROP COLUMN IF EXISTS event_id,
    DROP COLUMN IF EXISTS delivery_seq,
    DROP COLUMN IF EXISTS account_seq,
    DROP COLUMN IF EXISTS target_device_id,
    DROP COLUMN IF EXISTS qts_count,
    DROP COLUMN IF EXISTS pts_count;

ALTER TABLE qts_messages
    DROP COLUMN IF EXISTS event_id,
    DROP COLUMN IF EXISTS delivery_seq,
    DROP COLUMN IF EXISTS account_seq,
    DROP COLUMN IF EXISTS target_device_id,
    DROP COLUMN IF EXISTS qts_count,
    DROP COLUMN IF EXISTS pts_count;

ALTER TABLE pts_messages
    DROP COLUMN IF EXISTS event_id,
    DROP COLUMN IF EXISTS delivery_seq,
    DROP COLUMN IF EXISTS account_seq,
    DROP COLUMN IF EXISTS target_device_id,
    DROP COLUMN IF EXISTS qts_count,
    DROP COLUMN IF EXISTS pts_count;
