CREATE TABLE IF NOT EXISTS device_push_tokens (
    app_id        BIGINT NOT NULL,
    user_id       BIGINT NOT NULL,
    device_id     BIGINT NOT NULL,
    token         TEXT NOT NULL,
    platform      TEXT NOT NULL,
    registered_at BIGINT NOT NULL DEFAULT 0,
    updated_at    BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (app_id, user_id, device_id)
);

CREATE TABLE IF NOT EXISTS admin_user_devices (
    app_id        BIGINT NOT NULL,
    user_id       BIGINT NOT NULL,
    tenant_id     UUID NOT NULL,
    device_id     BIGINT NOT NULL,
    platform      VARCHAR(64) NOT NULL,
    status        VARCHAR(32) NOT NULL DEFAULT 'active',
    first_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_seen_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_ip       VARCHAR(128),
    user_agent    TEXT,
    capabilities  TEXT NOT NULL DEFAULT '{}',
    revoked_at    TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (app_id, user_id, device_id)
);

CREATE INDEX IF NOT EXISTS idx_admin_user_devices_tenant_user
    ON admin_user_devices (tenant_id, user_id);

CREATE INDEX IF NOT EXISTS idx_admin_user_devices_last_seen
    ON admin_user_devices (last_seen_at DESC);

CREATE INDEX IF NOT EXISTS idx_admin_user_devices_status
    ON admin_user_devices (tenant_id, status);

INSERT INTO admin_user_devices (
    app_id,
    user_id,
    tenant_id,
    device_id,
    platform,
    status,
    first_seen_at,
    last_seen_at,
    created_at,
    updated_at
)
SELECT
    t.app_id,
    t.user_id,
    u.tenant_id,
    t.device_id,
    t.platform,
    'active',
    to_timestamp(t.registered_at),
    to_timestamp(t.registered_at),
    NOW(),
    NOW()
FROM device_push_tokens t
INNER JOIN users u ON u.id = t.user_id
ON CONFLICT (app_id, user_id, device_id) DO UPDATE SET
    platform = EXCLUDED.platform,
    status = CASE
        WHEN admin_user_devices.revoked_at IS NULL THEN 'active'
        ELSE admin_user_devices.status
    END,
    last_seen_at = GREATEST(admin_user_devices.last_seen_at, EXCLUDED.last_seen_at),
    updated_at = NOW();
