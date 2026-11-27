-- Scope lookup for authenticated device-token registration. Only session coordinates are projected.
CREATE MATERIALIZED VIEW IF NOT EXISTS auth_session_aggregate_by_device AS
    SELECT tenant_id, app_id, device_id, row_kind, user_id, protocol_session_id,
           auth_session_id, due_shard, event_id
    FROM auth_session_aggregate
    WHERE tenant_id IS NOT NULL AND app_id IS NOT NULL AND device_id IS NOT NULL
      AND row_kind = 'session' AND user_id IS NOT NULL AND protocol_session_id IS NOT NULL
      AND auth_session_id IS NOT NULL AND due_shard IS NOT NULL AND event_id IS NOT NULL
    PRIMARY KEY ((tenant_id, app_id, device_id), row_kind, user_id, protocol_session_id,
                 auth_session_id, due_shard, event_id)
    WITH synchronous_updates = true;
