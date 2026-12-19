ALTER TABLE mp_auth.mfa_challenge ADD COLUMN console_throttle_subject text;

-- A primary credential, account address, or authenticator change invalidates an
-- outstanding login challenge without persisting the credential in the challenge.
CREATE FUNCTION mp_identity.console_mfa_login_digest(
    p_password_hash text, p_public_id uuid, p_username text, p_email text, p_envelope bytea
)
RETURNS bytea
LANGUAGE sql STABLE SET search_path = pg_catalog AS $$
    SELECT sha256(convert_to(jsonb_build_array(
        p_password_hash, p_public_id, p_username, p_email
    )::text, 'UTF8') || coalesce(p_envelope, ''::bytea));
$$;

CREATE FUNCTION mp_identity.start_bound_console_mfa_challenge(
    p_tenant uuid, p_user bigint, p_audience text, p_now timestamptz, p_subject text
)
RETURNS uuid
LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    binding bytea;
    challenge uuid;
BEGIN
    SELECT mp_identity.console_mfa_login_digest(
        u.password_hash, u.public_id, u.username, u.email, u.mfa_secret_enc
    ) INTO binding
    FROM public.users u
    WHERE u.tenant_id = p_tenant AND u.id = p_user
      AND p_tenant::text = current_setting('ab.tenant_id', true)
      AND u.account_kind = CASE p_audience
          WHEN 'mp-dev' THEN 'developer' WHEN 'mp-tenant' THEN 'tenant_staff' WHEN 'mp-ops' THEN 'operator'
      END
      AND (p_audience = 'mp-ops') = (p_tenant = '00000000-0000-0000-0000-000000000000')
      AND u.is_active AND u.deleted_at IS NULL AND u.mfa_enabled
    FOR NO KEY UPDATE;
    IF NOT FOUND OR p_subject !~ ('^console:' || p_audience || ':[0-9a-f]{64}$') THEN
        RETURN NULL;
    END IF;

    SELECT id INTO challenge FROM mp_auth.mfa_challenge
    WHERE console_tenant_id = p_tenant AND console_audience = p_audience
      AND subject_kind = 'console' AND subject_id = p_user::text AND method = 'totp'
      AND verified_at IS NULL AND expires_at > p_now
      AND code_hash = binding AND console_throttle_subject = p_subject
    ORDER BY expires_at DESC, id LIMIT 1;
    IF FOUND THEN
        RETURN challenge;
    END IF;

    INSERT INTO mp_auth.mfa_challenge
        (id, subject_kind, subject_id, method, code_hash, expires_at, created_at, updated_at,
         console_tenant_id, console_audience, console_throttle_subject)
    VALUES
        (gen_random_uuid(), 'console', p_user::text, 'totp', binding, p_now + interval '5 minutes',
         p_now, p_now, p_tenant, p_audience, p_subject)
    RETURNING id INTO challenge;
    RETURN challenge;
END;
$$;

-- Expose only the account coordinates of one usable bound challenge before RLS is set.
CREATE FUNCTION mp_identity.locate_console_mfa_login(
    p_challenge uuid, p_audience text, p_host text, p_now timestamptz
)
RETURNS TABLE (tenant_id uuid, user_id bigint, throttle_subject text)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH candidate AS MATERIALIZED (
        SELECT c.console_tenant_id, c.subject_id, c.code_hash, c.console_throttle_subject
        FROM mp_auth.mfa_challenge c
        WHERE c.id = p_challenge AND c.console_audience = p_audience
          AND c.subject_kind = 'console' AND c.method = 'totp'
          AND c.verified_at IS NULL AND c.attempts < 5 AND c.expires_at > p_now
          AND c.code_hash IS NOT NULL AND c.console_throttle_subject IS NOT NULL
    )
    SELECT u.tenant_id, u.id, c.console_throttle_subject
    FROM candidate c JOIN public.users u
      ON u.tenant_id = c.console_tenant_id AND u.id = c.subject_id::bigint
    WHERE u.is_active AND u.deleted_at IS NULL AND u.mfa_enabled
      AND u.account_kind = CASE p_audience
          WHEN 'mp-dev' THEN 'developer' WHEN 'mp-tenant' THEN 'tenant_staff' WHEN 'mp-ops' THEN 'operator'
      END
      AND (p_audience = 'mp-ops') = (u.tenant_id = '00000000-0000-0000-0000-000000000000')
      AND c.code_hash = mp_identity.console_mfa_login_digest(
          u.password_hash, u.public_id, u.username, u.email, u.mfa_secret_enc)
      AND (p_audience <> 'mp-tenant' OR EXISTS (
          SELECT 1 FROM mp_saas.tenant_domain d
          WHERE d.tenant_id = u.tenant_id AND d.kind = 'console' AND d.state = 'active'
            AND lower(d.domain) = p_host
      ));
$$;

-- The caller locks the account, rechecks the bound challenge, and commits the
-- recovery-code removal and new session in the same transaction.
CREATE FUNCTION mp_identity.verify_console_recovery_code(
    p_tenant uuid, p_user bigint, p_audience text, p_challenge uuid,
    p_now timestamptz, p_hash text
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
      AND console_throttle_subject IS NOT NULL
      AND verified_at IS NULL AND attempts < 5 AND expires_at > p_now
    FOR NO KEY UPDATE;
    IF NOT FOUND THEN
        RETURN false;
    END IF;

    UPDATE public.users SET mfa_recovery_hashes = array_remove(mfa_recovery_hashes, p_hash)
    WHERE tenant_id = p_tenant AND id = p_user AND p_hash = ANY(mfa_recovery_hashes);
    IF FOUND THEN
        UPDATE mp_auth.mfa_challenge SET verified_at = p_now WHERE id = p_challenge;
        RETURN true;
    END IF;

    UPDATE mp_auth.mfa_challenge SET attempts = attempts + 1 WHERE id = p_challenge;
    RETURN false;
END;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.console_mfa_login_digest(text, uuid, text, text, bytea),
    mp_identity.start_bound_console_mfa_challenge(uuid, bigint, text, timestamptz, text),
    mp_identity.locate_console_mfa_login(uuid, text, text, timestamptz),
    mp_identity.verify_console_recovery_code(uuid, bigint, text, uuid, timestamptz, text) FROM PUBLIC;
