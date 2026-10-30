-- Auth-session records and logout outbox events share one exact-session
-- aggregate partition. Event rows are located through the views below.
CREATE TABLE IF NOT EXISTS auth_session_aggregate (
    tenant_id uuid,
    app_id bigint,
    user_id bigint,
    device_id bigint,
    protocol_session_id bigint,
    auth_session_id uuid,
    row_kind text,
    token_hash text,
    token_prefix text,
    ip text,
    user_agent text,
    platform_id text,
    created_at timestamp,
    last_seen_at timestamp,
    expires_at timestamp,
    revoked_at timestamp,
    active boolean,
    event_id uuid,
    event_kind text,
    payload_reason text,
    status text,
    retry_count int,
    next_attempt_at timestamp,
    lease_owner text,
    lease_token uuid,
    lease_expires_at timestamp,
    last_error text,
    event_created_at timestamp,
    delivered_at timestamp,
    due_shard tinyint,
    due_at timestamp,
    PRIMARY KEY ((tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id), row_kind, due_shard, event_id)
);

CREATE MATERIALIZED VIEW IF NOT EXISTS auth_session_aggregate_by_event AS
    SELECT * FROM auth_session_aggregate
    WHERE event_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL
      AND user_id IS NOT NULL AND device_id IS NOT NULL AND protocol_session_id IS NOT NULL
      AND auth_session_id IS NOT NULL AND row_kind IS NOT NULL AND due_shard IS NOT NULL
    PRIMARY KEY ((app_id, event_id), tenant_id, user_id, device_id, protocol_session_id, auth_session_id, row_kind, due_shard);

CREATE MATERIALIZED VIEW IF NOT EXISTS auth_session_aggregate_by_session AS
    SELECT * FROM auth_session_aggregate
    WHERE event_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL
      AND user_id IS NOT NULL AND device_id IS NOT NULL AND protocol_session_id IS NOT NULL
      AND auth_session_id IS NOT NULL AND row_kind IS NOT NULL AND due_shard IS NOT NULL
    PRIMARY KEY ((app_id, auth_session_id), row_kind, due_shard, event_id, tenant_id, user_id, device_id, protocol_session_id);

CREATE MATERIALIZED VIEW IF NOT EXISTS auth_session_aggregate_due AS
    SELECT * FROM auth_session_aggregate
    WHERE event_id IS NOT NULL AND due_shard IS NOT NULL AND due_at IS NOT NULL AND tenant_id IS NOT NULL
      AND app_id IS NOT NULL AND user_id IS NOT NULL AND device_id IS NOT NULL
      AND protocol_session_id IS NOT NULL AND auth_session_id IS NOT NULL AND row_kind IS NOT NULL
    PRIMARY KEY ((due_shard), due_at, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, row_kind, event_id);
