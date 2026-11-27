-- Finds the previous physical token without scanning other devices in the host.
CREATE INDEX idx_device_token_endpoint_owners_device_slot
    ON ab_im.device_token_endpoint_owners
    (tenant_id, app_id, device_id, token_type, app_sandbox, token_hash);
