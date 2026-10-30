-- Add four-layer delivery metadata to PostgreSQL updates tables.

ALTER TABLE pts_messages
    ADD COLUMN IF NOT EXISTS pts_count INT NULL,
    ADD COLUMN IF NOT EXISTS qts_count INT NULL,
    ADD COLUMN IF NOT EXISTS target_device_id BIGINT NULL,
    ADD COLUMN IF NOT EXISTS account_seq BIGINT NULL,
    ADD COLUMN IF NOT EXISTS delivery_seq BIGINT NULL,
    ADD COLUMN IF NOT EXISTS event_id TEXT NULL;

ALTER TABLE qts_messages
    ADD COLUMN IF NOT EXISTS pts_count INT NULL,
    ADD COLUMN IF NOT EXISTS qts_count INT NULL,
    ADD COLUMN IF NOT EXISTS target_device_id BIGINT NULL,
    ADD COLUMN IF NOT EXISTS account_seq BIGINT NULL,
    ADD COLUMN IF NOT EXISTS delivery_seq BIGINT NULL,
    ADD COLUMN IF NOT EXISTS event_id TEXT NULL;

ALTER TABLE channel_pts_messages
    ADD COLUMN IF NOT EXISTS pts_count INT NULL,
    ADD COLUMN IF NOT EXISTS qts_count INT NULL,
    ADD COLUMN IF NOT EXISTS target_device_id BIGINT NULL,
    ADD COLUMN IF NOT EXISTS account_seq BIGINT NULL,
    ADD COLUMN IF NOT EXISTS delivery_seq BIGINT NULL,
    ADD COLUMN IF NOT EXISTS event_id TEXT NULL;

ALTER TABLE seq_queue
    ADD COLUMN IF NOT EXISTS pts_count INT NULL,
    ADD COLUMN IF NOT EXISTS qts_count INT NULL,
    ADD COLUMN IF NOT EXISTS target_device_id BIGINT NULL,
    ADD COLUMN IF NOT EXISTS account_seq BIGINT NULL,
    ADD COLUMN IF NOT EXISTS delivery_seq BIGINT NULL,
    ADD COLUMN IF NOT EXISTS event_id TEXT NULL;

CREATE TABLE IF NOT EXISTS account_seq_counters (
    partition_key TEXT PRIMARY KEY,
    shard_id INT NOT NULL DEFAULT 0,
    counter_value BIGINT NOT NULL DEFAULT 0,
    deleted_value BIGINT NOT NULL DEFAULT 0,
    confirmed_value BIGINT NOT NULL DEFAULT 0,
    last_update_time BIGINT NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_account_seq_shard
    ON account_seq_counters(shard_id);

CREATE TABLE IF NOT EXISTS delivery_seq_counters (
    partition_key TEXT PRIMARY KEY,
    shard_id INT NOT NULL DEFAULT 0,
    counter_value BIGINT NOT NULL DEFAULT 0,
    deleted_value BIGINT NOT NULL DEFAULT 0,
    confirmed_value BIGINT NOT NULL DEFAULT 0,
    last_update_time BIGINT NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_delivery_seq_shard
    ON delivery_seq_counters(shard_id);

CREATE TABLE IF NOT EXISTS delivery_msg_id_map (
    app_id       BIGINT NOT NULL,
    user_id      BIGINT NOT NULL,
    device_id    BIGINT NOT NULL,
    msg_id       BIGINT NOT NULL,
    delivery_seq BIGINT NOT NULL,
    created_at   BIGINT NOT NULL,
    expires_at   BIGINT NOT NULL,
    PRIMARY KEY (app_id, user_id, device_id, msg_id)
);

CREATE INDEX IF NOT EXISTS idx_delivery_msg_id_map_expires_at
    ON delivery_msg_id_map(expires_at);

CREATE TABLE IF NOT EXISTS event_dedup (
    event_id TEXT PRIMARY KEY,
    expires_at BIGINT NOT NULL,
    created_at BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_event_dedup_expires_at
    ON event_dedup(expires_at);

CREATE TABLE IF NOT EXISTS external_push_failures (
    failure_id TEXT PRIMARY KEY,
    app_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    device_id BIGINT NULL,
    device_ids JSONB NOT NULL,
    push_type TEXT NOT NULL,
    provider TEXT NOT NULL,
    provider_error TEXT NOT NULL,
    event_id_or_msg_id TEXT NULL,
    attempt_count INT NOT NULL DEFAULT 0,
    first_failed_at BIGINT NOT NULL,
    last_failed_at BIGINT NOT NULL,
    next_retry_at BIGINT NULL,
    status TEXT NOT NULL,
    last_error TEXT NULL,
    next_retry_at_or_status TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_external_push_failures_due
    ON external_push_failures(status, next_retry_at)
    WHERE status IN ('pending', 'retrying');

CREATE UNIQUE INDEX IF NOT EXISTS uq_external_push_failures_scope
    ON external_push_failures(
        app_id,
        user_id,
        COALESCE(device_id, 0),
        push_type,
        COALESCE(event_id_or_msg_id, 'none'),
        provider
    );
