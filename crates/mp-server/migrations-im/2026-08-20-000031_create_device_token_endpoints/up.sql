CREATE TABLE IF NOT EXISTS device_token_endpoints (
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    token_type INTEGER NOT NULL,
    app_sandbox BOOLEAN NOT NULL,
    token_hash TEXT NOT NULL,
    encrypted_token BYTEA NOT NULL,
    token_key_version BIGINT NOT NULL,
    encrypted_secret BYTEA,
    secret_key_version BIGINT,
    no_muted BOOLEAN NOT NULL,
    version BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash),
    CHECK (app_id > 0),
    CHECK (token_type > 0),
    CHECK (token_key_version > 0),
    CHECK (secret_key_version IS NULL OR secret_key_version > 0),
    CHECK ((encrypted_secret IS NULL) = (secret_key_version IS NULL)),
    CHECK (version > 0)
);

CREATE TABLE IF NOT EXISTS device_token_endpoint_locks (
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    token_type INTEGER NOT NULL,
    app_sandbox BOOLEAN NOT NULL,
    token_hash TEXT NOT NULL,
    PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash)
);

CREATE TABLE IF NOT EXISTS device_token_endpoint_owners (
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    token_type INTEGER NOT NULL,
    app_sandbox BOOLEAN NOT NULL,
    token_hash TEXT NOT NULL,
    user_id BIGINT NOT NULL,
    device_id BIGINT NOT NULL,
    PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash, user_id, device_id),
    FOREIGN KEY (tenant_id, app_id, token_type, app_sandbox, token_hash)
      REFERENCES device_token_endpoints (tenant_id, app_id, token_type, app_sandbox, token_hash)
      ON DELETE CASCADE,
    CHECK (user_id > 0),
    CHECK (device_id > 0)
);

CREATE TABLE IF NOT EXISTS device_token_endpoint_outbox (
    event_id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    token_type INTEGER NOT NULL,
    app_sandbox BOOLEAN NOT NULL,
    token_hash TEXT NOT NULL,
    version BIGINT NOT NULL,
    kind VARCHAR(32) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    status VARCHAR(16) NOT NULL DEFAULT 'pending',
    retry_count BIGINT NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL,
    lease_owner TEXT,
    lease_token UUID,
    lease_expires_at TIMESTAMPTZ,
    last_error TEXT,
    delivered_at TIMESTAMPTZ,
    CHECK (version > 0)
);

CREATE INDEX IF NOT EXISTS idx_device_token_endpoint_owners_lookup
    ON device_token_endpoint_owners (
        tenant_id, app_id, user_id, device_id, token_type, app_sandbox, token_hash
);

CREATE INDEX IF NOT EXISTS idx_device_token_endpoints_token_key_version
    ON device_token_endpoints (tenant_id, app_id, token_key_version);

CREATE INDEX IF NOT EXISTS idx_device_token_endpoints_secret_key_version
    ON device_token_endpoints (tenant_id, app_id, secret_key_version);

CREATE INDEX IF NOT EXISTS idx_device_token_endpoint_outbox_key
    ON device_token_endpoint_outbox
       (tenant_id, app_id, token_type, app_sandbox, token_hash, created_at);
