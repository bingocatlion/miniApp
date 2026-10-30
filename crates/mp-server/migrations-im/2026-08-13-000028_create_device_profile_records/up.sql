CREATE TABLE IF NOT EXISTS device_profile_records (
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    device_id BIGINT NOT NULL,
    platform VARCHAR(64) NOT NULL,
    device_model VARCHAR(256) NOT NULL,
    system_version VARCHAR(128) NOT NULL,
    app_version VARCHAR(128) NOT NULL,
    locale VARCHAR(64) NOT NULL,
    capabilities TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    version BIGINT NOT NULL DEFAULT 1,
    PRIMARY KEY (tenant_id, app_id, user_id, device_id),
    CHECK (app_id > 0),
    CHECK (user_id > 0),
    CHECK (device_id > 0),
    CHECK (version > 0)
);

CREATE INDEX IF NOT EXISTS idx_device_profile_records_user
    ON device_profile_records (tenant_id, app_id, user_id);
