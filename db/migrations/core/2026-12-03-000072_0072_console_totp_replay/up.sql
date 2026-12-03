ALTER TABLE public.users ADD COLUMN mfa_last_step bigint;

-- Called inside the same transaction as password revalidation and session creation.
-- A rejected code commits the attempt counter without creating a console session.
CREATE FUNCTION mp_identity.verify_console_totp_step(
    p_tenant uuid, p_user bigint, p_audience text, p_challenge uuid,
    p_now timestamptz, p_step bigint
)
RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    PERFORM 1 FROM public.users
    WHERE tenant_id = p_tenant AND id = p_user
      AND tenant_id::text = current_setting('ab.tenant_id', true)
      AND account_kind = CASE p_audience
          WHEN 'mp-dev' THEN 'developer' WHEN 'mp-tenant' THEN 'tenant_staff' WHEN 'mp-ops' THEN 'operator'
      END
      AND (p_audience = 'mp-ops') = (tenant_id = '00000000-0000-0000-0000-000000000000')
      AND is_active AND deleted_at IS NULL AND mfa_enabled
    FOR NO KEY UPDATE;
    IF NOT FOUND THEN
        RETURN false;
    END IF;

    PERFORM 1 FROM mp_auth.mfa_challenge
    WHERE id = p_challenge AND console_tenant_id = p_tenant AND console_audience = p_audience
      AND subject_kind = 'console' AND subject_id = p_user::text AND method = 'totp'
      AND verified_at IS NULL AND attempts < 5 AND expires_at > p_now
    FOR NO KEY UPDATE;
    IF NOT FOUND THEN
        RETURN false;
    END IF;

    IF p_step >= 0 AND abs(floor(extract(epoch FROM p_now) / 30) - p_step) <= 1 THEN
        UPDATE public.users SET mfa_last_step = p_step
        WHERE tenant_id = p_tenant AND id = p_user AND (mfa_last_step IS NULL OR mfa_last_step < p_step);
        IF FOUND THEN
            UPDATE mp_auth.mfa_challenge SET verified_at = p_now WHERE id = p_challenge;
            RETURN true;
        END IF;
    END IF;

    UPDATE mp_auth.mfa_challenge SET attempts = attempts + 1 WHERE id = p_challenge;
    RETURN false;
END;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.verify_console_totp_step(uuid, bigint, text, uuid, timestamptz, bigint) FROM PUBLIC;
