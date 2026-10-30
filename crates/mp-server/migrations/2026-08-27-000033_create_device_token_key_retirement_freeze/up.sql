CREATE TABLE IF NOT EXISTS device_token_key_retirement_freeze (
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    key_version BIGINT NOT NULL,
    generation BIGINT NOT NULL,
    owner TEXT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL,
    active BOOLEAN NOT NULL DEFAULT TRUE,
    PRIMARY KEY (tenant_id, app_id, key_version),
    CHECK (app_id > 0),
    CHECK (key_version > 0),
    CHECK (generation > 0),
    CHECK (length(owner) BETWEEN 1 AND 255)
);
