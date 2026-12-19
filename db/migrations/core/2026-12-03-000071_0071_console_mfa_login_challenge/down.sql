DROP FUNCTION mp_identity.start_console_mfa_challenge(uuid, bigint, text, timestamptz);
ALTER TABLE mp_auth.mfa_challenge
    DROP COLUMN console_audience,
    DROP COLUMN console_tenant_id;
