-- A host-mapped user must retain the specific host session that authorized the device.
CREATE OR REPLACE FUNCTION mp_auth.resolve_device_session(p_digest bytea, p_now timestamptz)
RETURNS TABLE (
    tenant_id uuid, host_app_id uuid, device_key_id uuid, user_id uuid,
    host_session_id uuid, created_at timestamptz, expires_at timestamptz
)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT s.tenant_id, d.host_app_id, s.device_key_id, s.user_id,
           s.host_session_id, s.created_at, s.expires_at
    FROM mp_auth.device_session s
    JOIN mp_auth.device_key d ON d.id = s.device_key_id AND d.tenant_id = s.tenant_id
    JOIN mp_identity.host_app h ON h.id = d.host_app_id AND h.tenant_id = s.tenant_id
    JOIN public.tenants t ON t.id = s.tenant_id
    LEFT JOIN mp_auth.mp_user u ON u.id = s.user_id AND u.tenant_id = s.tenant_id
    WHERE s.token_hash = p_digest AND octet_length(p_digest) = 32
      AND s.created_at <= p_now AND s.created_at > p_now - interval '24 hours'
      AND s.expires_at > p_now AND s.revoked_at IS NULL
      AND d.state = 'active' AND h.state = 'active' AND t.state = 'active'
      AND (s.user_id IS NULL OR (s.user_id = d.user_id AND u.state = 'active'
                                AND (u.source = 'native' OR u.host_app_id = h.id)))
      AND (u.source IS DISTINCT FROM 'host' OR s.host_session_id IS NOT NULL)
      AND (s.host_session_id IS NULL OR (u.source = 'host' AND EXISTS (
           SELECT 1 FROM mp_dist.host_session hs
           WHERE hs.id = s.host_session_id AND hs.tenant_id = s.tenant_id AND hs.host_app_id = h.id
             AND hs.user_id = s.user_id AND hs.expires_at > p_now)))
    LIMIT 2;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.resolve_device_session(bytea, timestamptz) FROM PUBLIC;
