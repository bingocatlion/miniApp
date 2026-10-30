CREATE TABLE IF NOT EXISTS device_token_endpoint_aggregate (
    tenant_id uuid,
    app_id bigint,
    token_type int,
    app_sandbox boolean,
    token_hash text,
    row_kind text,
    row_id uuid,
    encrypted_token blob,
    token_key_version bigint,
    encrypted_secret blob,
    secret_key_version bigint,
    no_muted boolean,
    owner_snapshot text,
    version bigint,
    created_at timestamp,
    updated_at timestamp,
    event_id uuid,
    event_kind text,
    event_version bigint,
    event_created_at timestamp,
    status text,
    retry_count int,
    next_attempt_at timestamp,
    lease_owner text,
    lease_token uuid,
    lease_expires_at timestamp,
    last_error text,
    delivered_at timestamp,
    due_shard tinyint,
    due_at timestamp,
    PRIMARY KEY ((tenant_id, app_id, token_type, app_sandbox, token_hash), row_kind, row_id)
);

CREATE TABLE IF NOT EXISTS device_token_endpoint_owner_lookup (
    tenant_id uuid,
    app_id bigint,
    user_id bigint,
    device_id bigint,
    token_type int,
    app_sandbox boolean,
    token_hash text,
    PRIMARY KEY ((tenant_id, app_id, user_id, device_id), token_type, app_sandbox, token_hash)
);

CREATE TABLE IF NOT EXISTS device_token_endpoint_key_version_lookup (
    tenant_id uuid,
    app_id bigint,
    key_version bigint,
    material_kind text,
    token_type int,
    app_sandbox boolean,
    token_hash text,
    PRIMARY KEY ((tenant_id, app_id, key_version), material_kind, token_type, app_sandbox, token_hash)
);

CREATE TABLE IF NOT EXISTS device_token_endpoint_outbox_by_event (
    event_id uuid PRIMARY KEY,
    tenant_id uuid,
    app_id bigint,
    token_type int,
    app_sandbox boolean,
    token_hash text,
    row_id uuid,
    due_shard tinyint
);

CREATE TABLE IF NOT EXISTS device_token_endpoint_outbox_due (
    due_shard tinyint,
    due_at timestamp,
    event_id uuid,
    PRIMARY KEY ((due_shard), due_at, event_id)
);
