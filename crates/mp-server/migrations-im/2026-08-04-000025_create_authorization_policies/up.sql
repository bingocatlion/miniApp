CREATE TABLE IF NOT EXISTS authorization_policies (
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    authorization_ttl_days INTEGER NOT NULL CHECK (authorization_ttl_days > 0),
    version BIGINT NOT NULL CHECK (version > 0),
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_by_session_id UUID NOT NULL,
    PRIMARY KEY (tenant_id, app_id, user_id)
);

CREATE TABLE IF NOT EXISTS authorization_policy_audit (
    event_id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    old_ttl_days INTEGER,
    new_ttl_days INTEGER NOT NULL,
    policy_version BIGINT NOT NULL,
    actor_session_id UUID NOT NULL,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
