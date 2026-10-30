CREATE TABLE IF NOT EXISTS device_token_key_retirement_freeze (
    tenant_id uuid,
    app_id bigint,
    key_version bigint,
    generation bigint,
    owner text,
    started_at timestamp,
    active boolean,
    PRIMARY KEY ((tenant_id, app_id, key_version))
);
