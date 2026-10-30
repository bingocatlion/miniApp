CREATE TABLE IF NOT EXISTS device_token_key_retirement_audit (
    tenant_id uuid,
    app_id bigint,
    key_version bigint,
    created_at timestamp,
    event_id uuid,
    reference_count bigint,
    PRIMARY KEY ((tenant_id, app_id, key_version), created_at, event_id)
);
