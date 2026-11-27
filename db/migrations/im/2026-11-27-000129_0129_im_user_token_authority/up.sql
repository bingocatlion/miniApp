-- Associate an opaque IM authorization reference with an exact OAuth access token.
ALTER TABLE mp_auth.access_token ADD COLUMN im_session_id uuid;
CREATE INDEX ix_access_token_im_session ON mp_auth.access_token (im_session_id)
    WHERE im_session_id IS NOT NULL;

-- Private to the two entry points below. Return no authority for an unrelated bearer.
CREATE FUNCTION mp_im.resolve_user_im_access(
    p_tenant uuid, p_user uuid, p_host uuid, p_device uuid,
    p_environment mp_platform.environment, p_digest bytea, p_session uuid, p_now timestamptz
) RETURNS TABLE (token_hash bytea, created_at timestamptz, expires_at timestamptz, denial text)
LANGUAGE sql STABLE SET search_path = pg_catalog AS $$
    WITH candidate AS MATERIALIZED (
        SELECT a.token_hash, a.tenant_id, a.user_id, a.kind, a.created_at, a.expires_at,
               a.client_id, a.scopes, a.refresh_family_id
        FROM mp_auth.access_token a
        WHERE a.created_at <= p_now AND a.expires_at > p_now AND a.revoked_at IS NULL
          AND ((p_session IS NULL AND octet_length(p_digest) = 32 AND a.token_hash = p_digest)
            OR (p_digest IS NULL AND a.im_session_id = p_session))
        LIMIT 2
    )
    SELECT a.token_hash, a.created_at, least(a.expires_at, f.absolute_expires_at),
           CASE
               WHEN ('im.session' = ANY (a.scopes)) IS NOT TRUE THEN 'scope_required'
               WHEN NOT EXISTS (
                   SELECT 1
                   FROM mp_miniapp.miniapp m
                   JOIN mp_release.miniapp_host_binding b
                     ON b.tenant_id = m.tenant_id AND b.miniapp_id = m.id
                      AND b.host_app_id = p_host AND b.state = 'approved'
                   JOIN mp_auth.consent c
                     ON c.tenant_id = m.tenant_id AND c.miniapp_id = m.id
                      AND c.user_id = p_user AND c.revoked_at IS NULL
                      AND 'im.session' = ANY (c.scopes)
                   WHERE m.tenant_id = p_tenant AND m.state = 'active'
                     AND 'im.session' = ANY (m.approved_scopes)
                     AND (a.client_id = m.app_id || '.sdk' OR EXISTS (
                         SELECT 1 FROM mp_auth.oauth_client client
                         WHERE client.tenant_id = m.tenant_id AND client.miniapp_id = m.id
                           AND client.environment = p_environment AND client.client_id = a.client_id
                     ))
               ) THEN 'revoked'
           END
    FROM candidate a
    LEFT JOIN mp_auth.refresh_family f
      ON f.id = a.refresh_family_id AND f.tenant_id = p_tenant AND f.user_id = p_user
       AND f.client_id = a.client_id AND f.state = 'active' AND f.absolute_expires_at > p_now
       AND (f.device_key_id IS NULL OR f.device_key_id = p_device)
    WHERE (SELECT count(*) FROM candidate) = 1
      AND a.tenant_id = p_tenant AND a.user_id = p_user AND a.kind = 'user'
      AND (a.refresh_family_id IS NULL OR f.id IS NOT NULL);
$$;
REVOKE ALL ON FUNCTION mp_im.resolve_user_im_access(
    uuid,uuid,uuid,uuid,mp_platform.environment,bytea,uuid,timestamptz
) FROM PUBLIC;

-- Reserve the IM identity only after matching both presented credentials.
CREATE FUNCTION mp_im.prepare_user_credentials(
    p_tenant uuid, p_access_digest bytea, p_device_digest bytea, p_device uuid,
    p_environment mp_platform.environment, p_candidate bigint, p_now timestamptz
) RETURNS TABLE (
    denial text, auth_session_id uuid, im_app_id bigint, im_user_id bigint,
    im_device_id bigint, expires_at timestamptz, device_auth_session_id uuid
)
LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    binding record;
    access record;
    prepared record;
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant THEN
        RAISE EXCEPTION 'IM user credential scope mismatch' USING ERRCODE = '42501';
    END IF;
    WITH active AS MATERIALIZED (SELECT * FROM mp_auth.resolve_device_session(p_device_digest, p_now))
    SELECT * INTO binding FROM active WHERE (SELECT count(*) FROM active) = 1;
    IF NOT FOUND OR binding.tenant_id <> p_tenant OR binding.device_key_id <> p_device THEN
        denial := 'revoked'; RETURN NEXT; RETURN;
    END IF;
    IF binding.user_id IS NULL THEN
        denial := 'account_not_bound'; RETURN NEXT; RETURN;
    END IF;

    SELECT * INTO access FROM mp_im.resolve_user_im_access(
        p_tenant, binding.user_id, binding.host_app_id, p_device,
        p_environment, p_access_digest, NULL, p_now
    );
    IF NOT FOUND OR access.denial IS NOT NULL THEN
        denial := coalesce(access.denial, 'revoked'); RETURN NEXT; RETURN;
    END IF;

    SELECT * INTO prepared FROM mp_im.prepare_device_credentials(
        p_tenant, p_device_digest, p_device, p_environment, p_candidate, p_now
    );
    IF NOT FOUND OR prepared.denial IS NOT NULL THEN
        denial := coalesce(prepared.denial, 'revoked'); RETURN NEXT; RETURN;
    END IF;

    UPDATE mp_auth.access_token a
    SET im_session_id = coalesce(a.im_session_id, mp_platform.uuid_v7())
    WHERE a.tenant_id = p_tenant AND a.token_hash = access.token_hash
      AND a.created_at = access.created_at AND a.user_id = binding.user_id
      AND a.kind = 'user' AND a.revoked_at IS NULL AND a.expires_at > p_now
      AND 'im.session' = ANY (a.scopes)
    RETURNING a.im_session_id INTO auth_session_id;
    IF NOT FOUND THEN
        denial := 'revoked'; RETURN NEXT; RETURN;
    END IF;

    device_auth_session_id := prepared.auth_session_id;
    im_app_id := prepared.im_app_id;
    im_user_id := prepared.im_user_id;
    im_device_id := prepared.im_device_id;
    expires_at := least(prepared.expires_at, access.expires_at);
    RETURN NEXT;
END;
$$;
REVOKE ALL ON FUNCTION mp_im.prepare_user_credentials(
    uuid,bytea,bytea,uuid,mp_platform.environment,bigint,timestamptz
) FROM PUBLIC;

-- Revalidate the exact access and device sessions, even after a detached resume.
CREATE FUNCTION mp_im.read_platform_wire2_user_session(
    p_tenant uuid, p_access uuid, p_device_session uuid, p_app bigint,
    p_user bigint, p_device bigint, p_now timestamptz
) RETURNS TABLE (host_app_id uuid, device_key_id uuid, expires_at timestamptz)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT d.host_app_id, d.device_key_id, least(d.expires_at, a.expires_at)
    FROM mp_im.read_platform_wire2_device_session(
        p_tenant, p_device_session, p_app, p_user, p_device, p_now
    ) d
    JOIN mp_im.user_map u ON u.tenant_id = p_tenant AND u.im_user_id = p_user
    JOIN ab_im.tenant_app_id_mappings m
      ON m.tenant_id = p_tenant AND m.app_id = p_app AND m.ab_app_id = d.host_app_id
    CROSS JOIN LATERAL mp_im.resolve_user_im_access(
        p_tenant, u.mp_user_id, d.host_app_id, d.device_key_id,
        m.environment, NULL, p_access, p_now
    ) a
    WHERE a.denial IS NULL;
$$;
REVOKE ALL ON FUNCTION mp_im.read_platform_wire2_user_session(
    uuid,uuid,uuid,bigint,bigint,bigint,timestamptz
) FROM PUBLIC;
