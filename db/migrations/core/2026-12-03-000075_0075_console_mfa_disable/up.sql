-- Owner checks mirror the live membership rules used by console MFA policy.
CREATE FUNCTION mp_identity.console_mfa_disable_forbidden(p_tenant uuid, p_user bigint)
RETURNS boolean
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH RECURSIVE account AS (
        SELECT u.account_kind
        FROM public.users u
        WHERE u.tenant_id = p_tenant AND u.id = p_user
          AND u.tenant_id::text = current_setting('ab.tenant_id', true)
          AND u.is_active AND u.deleted_at IS NULL
    ), tenant_roles(role) AS (
        SELECT 'u:' || p_user::text FROM account WHERE account_kind = 'tenant_staff'
        UNION
        SELECT rule.v1::text
        FROM tenant_roles role
        JOIN public.casbin_rule rule ON rule.v0 = role.role
        WHERE rule.ptype = 'g' AND rule.v2 = p_tenant::text
    )
    SELECT account_kind = 'operator'
        OR EXISTS (SELECT 1 FROM tenant_roles WHERE role = 'tenant_owner')
        OR (account_kind = 'developer' AND EXISTS (
            SELECT 1 FROM mp_developer.developer_member member
            JOIN mp_developer.developer_org org ON org.id = member.org_id
            WHERE member.user_id = p_user AND member.role = 'owner' AND member.state = 'active'
              AND org.tenant_id = p_tenant AND org.state = 'active'
        ))
    FROM account;
$$;

-- A stop request shares a five-attempt window per account, independent of login
-- challenges. The caller commits the accepted proof and state change together.
CREATE FUNCTION mp_identity.verify_console_disable_step(
    p_tenant uuid, p_user bigint, p_audience text, p_now timestamptz, p_step bigint
)
RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    last_step bigint;
    challenge uuid;
    step_matches boolean;
    approved boolean;
BEGIN
    SELECT u.mfa_last_step INTO last_step FROM public.users u
    WHERE u.tenant_id = p_tenant AND u.id = p_user
      AND u.tenant_id::text = current_setting('ab.tenant_id', true)
      AND u.account_kind = CASE p_audience
          WHEN 'mp-dev' THEN 'developer' WHEN 'mp-tenant' THEN 'tenant_staff'
      END
      AND u.is_active AND u.deleted_at IS NULL AND u.mfa_enabled
    FOR NO KEY UPDATE;
    IF NOT FOUND OR p_now IS NULL
        OR mp_identity.console_mfa_disable_forbidden(p_tenant, p_user) IS DISTINCT FROM false THEN
        RETURN false;
    END IF;

    SELECT id INTO challenge FROM mp_auth.mfa_challenge
    WHERE console_tenant_id = p_tenant AND console_audience = p_audience
      AND subject_kind = 'console' AND subject_id = p_user::text AND method = 'disable_totp'
      AND verified_at IS NULL AND expires_at > p_now
    ORDER BY expires_at DESC, id LIMIT 1;
    IF NOT FOUND THEN
        INSERT INTO mp_auth.mfa_challenge
            (id, subject_kind, subject_id, method, expires_at, created_at, updated_at,
             console_tenant_id, console_audience)
        VALUES (gen_random_uuid(), 'console', p_user::text, 'disable_totp',
                p_now + interval '5 minutes', p_now, p_now, p_tenant, p_audience)
        RETURNING id INTO challenge;
    END IF;

    step_matches := coalesce(
        p_step >= 0 AND (last_step IS NULL OR p_step > last_step)
        AND abs(floor(extract(epoch FROM p_now) / 30) - p_step) <= 1, false
    );
    UPDATE mp_auth.mfa_challenge
    SET attempts = attempts + CASE WHEN step_matches THEN 0 ELSE 1 END,
        verified_at = CASE WHEN step_matches THEN p_now ELSE NULL END
    WHERE id = challenge AND verified_at IS NULL AND attempts < 5
    RETURNING verified_at IS NOT NULL INTO approved;
    RETURN coalesce(approved, false);
END;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.console_mfa_disable_forbidden(uuid, bigint),
    mp_identity.verify_console_disable_step(uuid, bigint, text, timestamptz, bigint) FROM PUBLIC;
