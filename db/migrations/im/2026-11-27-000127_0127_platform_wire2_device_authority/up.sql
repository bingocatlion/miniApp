-- Revalidate an opaque IM authorization reference without exposing the device bearer digest.
CREATE FUNCTION mp_im.read_platform_wire2_device_session(
    p_tenant uuid, p_session uuid, p_app bigint, p_user bigint,
    p_device bigint, p_now timestamptz
) RETURNS TABLE (host_app_id uuid, device_key_id uuid, expires_at timestamptz)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH candidate AS MATERIALIZED (
        SELECT s.token_hash, s.created_at, s.device_key_id, s.user_id
        FROM mp_auth.device_session s
        WHERE s.tenant_id = p_tenant AND s.im_session_id = p_session
          AND s.revoked_at IS NULL AND s.expires_at > p_now
          AND nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant
        LIMIT 2
    )
    SELECT live.host_app_id, live.device_key_id, least(live.expires_at, hs.expires_at)
    FROM candidate c
    JOIN LATERAL mp_auth.resolve_device_session(c.token_hash, p_now) live
      ON live.tenant_id = p_tenant AND live.created_at = c.created_at
       AND live.device_key_id = c.device_key_id AND live.user_id = c.user_id
    JOIN ab_im.tenant_app_id_mappings a
      ON a.tenant_id = p_tenant AND a.app_id = p_app AND a.ab_app_id = live.host_app_id
    JOIN mp_im.user_map u
      ON u.tenant_id = p_tenant AND u.im_user_id = p_user AND u.mp_user_id = c.user_id
    JOIN ab_im.device_ids d ON d.device_id = p_device AND d.device_key_id = c.device_key_id
    LEFT JOIN mp_dist.host_session hs
      ON hs.id = live.host_session_id AND hs.tenant_id = p_tenant
       AND hs.host_app_id = live.host_app_id AND hs.user_id = live.user_id
    WHERE (SELECT count(*) FROM candidate) = 1
      AND NOT EXISTS (
          SELECT 1 FROM mp_saas.tenant_settings ts
          WHERE ts.tenant_id = p_tenant AND (ts.auth_policy -> 'disabled_scopes') ? 'im.session'
      );
$$;
REVOKE ALL ON FUNCTION mp_im.read_platform_wire2_device_session(uuid,uuid,bigint,bigint,bigint,timestamptz) FROM PUBLIC;
