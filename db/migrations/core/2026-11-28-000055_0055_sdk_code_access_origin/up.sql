-- Retain access-token provenance even when the code does not grant offline access.
ALTER TABLE mp_auth.access_token ADD COLUMN origin_code_id uuid;
CREATE INDEX ix_access_token_live_code_origin
    ON mp_auth.access_token (tenant_id, origin_code_id)
    WHERE origin_code_id IS NOT NULL AND revoked_at IS NULL;
CREATE INDEX ix_refresh_family_live_code_origin
    ON mp_auth.refresh_family (tenant_id, origin_code_id)
    WHERE origin_code_id IS NOT NULL AND state = 'active';
