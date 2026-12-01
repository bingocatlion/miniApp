-- The physical-token partition remains the authority for encrypted material and its outbox.
-- This partition serializes publication for one device and push environment.
CREATE TABLE IF NOT EXISTS device_token_endpoint_device_slot (
    tenant_id uuid,
    app_id bigint,
    device_id bigint,
    token_type int,
    app_sandbox boolean,
    revision uuid,
    state blob,
    PRIMARY KEY ((tenant_id, app_id, device_id), token_type, app_sandbox)
);

-- Re-index existing owner projections by device, including accounts absent from a new request.
CREATE MATERIALIZED VIEW IF NOT EXISTS device_token_endpoint_owner_by_device AS
    SELECT tenant_id, app_id, device_id, token_type, app_sandbox, token_hash, user_id
    FROM device_token_endpoint_owner_lookup
    WHERE tenant_id IS NOT NULL AND app_id IS NOT NULL AND device_id IS NOT NULL
      AND token_type IS NOT NULL AND app_sandbox IS NOT NULL AND token_hash IS NOT NULL
      AND user_id IS NOT NULL
    PRIMARY KEY ((tenant_id, app_id, device_id), token_type, app_sandbox, token_hash, user_id)
    WITH synchronous_updates = true;
