-- Count attempts against a Redis-issued enrollment challenge. The caller locks and
-- rechecks the account and session, then commits activation together with verification.
CREATE FUNCTION mp_identity.verify_console_enrollment_step(
    p_tenant uuid, p_user bigint, p_audience text, p_challenge uuid,
    p_expires_at timestamptz, p_now timestamptz, p_step bigint
)
RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    step_matches boolean;
    approved boolean;
BEGIN
    IF p_now IS NULL OR p_expires_at IS NULL OR p_expires_at <= p_now
        OR p_expires_at > p_now + interval '10 minutes' THEN
        RETURN false;
    END IF;

    PERFORM 1 FROM public.users
    WHERE tenant_id = p_tenant AND id = p_user
      AND tenant_id::text = current_setting('ab.tenant_id', true)
      AND account_kind = CASE p_audience
          WHEN 'mp-dev' THEN 'developer' WHEN 'mp-tenant' THEN 'tenant_staff' WHEN 'mp-ops' THEN 'operator'
      END
      AND (p_audience = 'mp-ops') = (tenant_id = '00000000-0000-0000-0000-000000000000')
      AND is_active AND deleted_at IS NULL AND NOT mfa_enabled
    FOR NO KEY UPDATE;
    IF NOT FOUND THEN
        RETURN false;
    END IF;

    INSERT INTO mp_auth.mfa_challenge
        (id, subject_kind, subject_id, method, expires_at, created_at, updated_at, console_tenant_id, console_audience)
    VALUES
        (p_challenge, 'console', p_user::text, 'enroll_totp', p_expires_at, p_now, p_now, p_tenant, p_audience)
    ON CONFLICT (id) DO NOTHING;

    step_matches := coalesce(p_step >= 0 AND abs(floor(extract(epoch FROM p_now) / 30) - p_step) <= 1, false);
    UPDATE mp_auth.mfa_challenge
    SET attempts = attempts + CASE WHEN step_matches THEN 0 ELSE 1 END,
        verified_at = CASE WHEN step_matches THEN p_now ELSE NULL END
    WHERE id = p_challenge AND console_tenant_id = p_tenant AND console_audience = p_audience
      AND subject_kind = 'console' AND subject_id = p_user::text AND method = 'enroll_totp'
      AND expires_at = p_expires_at AND verified_at IS NULL AND attempts < 5
    RETURNING verified_at IS NOT NULL INTO approved;
    RETURN coalesce(approved, false);
END;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.verify_console_enrollment_step(uuid, bigint, text, uuid, timestamptz, timestamptz, bigint) FROM PUBLIC;
