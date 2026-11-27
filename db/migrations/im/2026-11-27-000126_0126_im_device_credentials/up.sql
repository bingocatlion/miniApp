-- Give the exact issuing device session an opaque protocol reference without copying its bearer digest.
ALTER TABLE mp_auth.device_session ADD COLUMN im_session_id uuid;
CREATE INDEX ix_device_session_im_session ON mp_auth.device_session (im_session_id)
    WHERE im_session_id IS NOT NULL;

CREATE FUNCTION mp_im.prepare_device_credentials(
    p_tenant uuid, p_digest bytea, p_device uuid, p_environment mp_platform.environment,
    p_candidate bigint, p_now timestamptz
) RETURNS TABLE (
    denial text, auth_session_id uuid, im_app_id bigint, im_user_id bigint,
    im_device_id bigint, expires_at timestamptz
)
LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    binding record;
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant THEN
        RAISE EXCEPTION 'IM device credential scope mismatch' USING ERRCODE = '42501';
    END IF;
    WITH active AS MATERIALIZED (SELECT * FROM mp_auth.resolve_device_session(p_digest, p_now))
    SELECT * INTO binding FROM active WHERE (SELECT count(*) FROM active) = 1;
    IF NOT FOUND OR binding.tenant_id <> p_tenant OR binding.device_key_id <> p_device THEN
        denial := 'revoked'; RETURN NEXT; RETURN;
    END IF;
    IF binding.user_id IS NULL THEN
        denial := 'account_not_bound'; RETURN NEXT; RETURN;
    END IF;
    IF EXISTS (
        SELECT 1 FROM mp_saas.tenant_settings ts
        WHERE ts.tenant_id = p_tenant AND (ts.auth_policy -> 'disabled_scopes') ? 'im.session'
    ) THEN
        denial := 'tenant_disabled'; RETURN NEXT; RETURN;
    END IF;
    SELECT m.app_id INTO im_app_id
    FROM ab_im.tenant_app_id_mappings m
    WHERE m.tenant_id = p_tenant AND m.ab_app_id = binding.host_app_id
      AND m.environment = p_environment AND m.app_id > 0;
    IF NOT FOUND THEN
        denial := 'host_not_enabled'; RETURN NEXT; RETURN;
    END IF;

    UPDATE mp_auth.device_session s
    SET im_session_id = coalesce(s.im_session_id, mp_platform.uuid_v7())
    WHERE s.tenant_id = p_tenant AND s.token_hash = p_digest AND s.created_at = binding.created_at
      AND s.device_key_id = p_device AND s.user_id = binding.user_id
      AND s.revoked_at IS NULL AND s.expires_at > p_now
    RETURNING s.im_session_id INTO auth_session_id;
    IF NOT FOUND THEN
        denial := 'revoked'; RETURN NEXT; RETURN;
    END IF;

    im_user_id := mp_im.allocate_protocol_user(p_tenant, binding.user_id);
    IF im_user_id IS NULL THEN
        denial := 'revoked'; RETURN NEXT; RETURN;
    END IF;

    INSERT INTO ab_im.device_ids AS ids (device_id, created_at, updated_at, device_key_id)
    SELECT p_candidate, extract(epoch FROM p_now)::bigint, extract(epoch FROM p_now)::bigint, p_device
    WHERE p_candidate > 0
      AND NOT EXISTS (SELECT 1 FROM ab_im.device_ids previous WHERE previous.device_key_id = p_device)
    ON CONFLICT DO NOTHING
    RETURNING ids.device_id INTO im_device_id;
    IF NOT FOUND THEN
        UPDATE ab_im.device_ids ids
        SET updated_at = greatest(ids.updated_at, extract(epoch FROM p_now)::bigint)
        WHERE ids.device_key_id = p_device
        RETURNING ids.device_id INTO im_device_id;
    END IF;
    IF im_device_id IS NULL THEN
        RAISE EXCEPTION 'IM device ID is already reserved' USING ERRCODE = '23505';
    END IF;

    SELECT CASE WHEN binding.host_session_id IS NULL THEN binding.expires_at
                WHEN hs.id IS NOT NULL THEN least(binding.expires_at, hs.expires_at) END
    INTO expires_at
    FROM (SELECT 1) anchor
    LEFT JOIN mp_dist.host_session hs ON hs.id = binding.host_session_id AND hs.tenant_id = p_tenant;
    RETURN NEXT;
END;
$$;
REVOKE ALL ON FUNCTION mp_im.prepare_device_credentials(uuid,bytea,uuid,mp_platform.environment,bigint,timestamptz) FROM PUBLIC;
