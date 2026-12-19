ALTER TABLE mp_auth.mfa_challenge
    ADD COLUMN console_tenant_id uuid,
    ADD COLUMN console_audience text;

-- Start or reuse one login challenge. A failed verification must not get a new
-- attempt budget by requesting a new challenge before the current deadline.
CREATE FUNCTION mp_identity.start_console_mfa_challenge(
    p_tenant uuid, p_user bigint, p_audience text, p_now timestamptz
)
RETURNS uuid
LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    challenge uuid;
BEGIN
    PERFORM 1 FROM public.users
    WHERE tenant_id = p_tenant AND id = p_user
      AND p_tenant::text = current_setting('ab.tenant_id', true)
      AND account_kind = CASE p_audience
          WHEN 'mp-dev' THEN 'developer' WHEN 'mp-tenant' THEN 'tenant_staff' WHEN 'mp-ops' THEN 'operator'
      END
      AND (p_audience = 'mp-ops') = (p_tenant = '00000000-0000-0000-0000-000000000000')
      AND is_active AND deleted_at IS NULL AND mfa_enabled
    FOR NO KEY UPDATE;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;

    SELECT id INTO challenge FROM mp_auth.mfa_challenge
    WHERE console_tenant_id = p_tenant AND console_audience = p_audience
      AND subject_kind = 'console' AND subject_id = p_user::text AND method = 'totp'
      AND verified_at IS NULL AND expires_at > p_now
    ORDER BY expires_at DESC, id LIMIT 1;
    IF FOUND THEN
        RETURN challenge;
    END IF;

    INSERT INTO mp_auth.mfa_challenge
        (id, subject_kind, subject_id, method, expires_at, created_at, updated_at, console_tenant_id, console_audience)
    VALUES
        (gen_random_uuid(), 'console', p_user::text, 'totp', p_now + interval '5 minutes', p_now, p_now, p_tenant, p_audience)
    RETURNING id INTO challenge;
    RETURN challenge;
END;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.start_console_mfa_challenge(uuid, bigint, text, timestamptz) FROM PUBLIC;
