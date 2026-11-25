-- Only a live device session can disclose the public certificate authority.
CREATE FUNCTION mp_auth.read_device_certificate_authority(p_digest bytea, p_now timestamptz)
RETURNS TABLE (
    tenant_id uuid, host_app_id uuid, device_key_id uuid, user_id uuid, host_session_id uuid,
    created_at timestamptz, expires_at timestamptz, public_key bytea, p2p_disabled boolean
)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT active.tenant_id, active.host_app_id, active.device_key_id, active.user_id,
           active.host_session_id, active.created_at, least(active.expires_at, hs.expires_at),
           d.public_key, coalesce((ts.auth_policy -> 'disabled_scopes') ? 'p2p', false)
    FROM mp_auth.resolve_device_session(p_digest, p_now) active
    JOIN mp_auth.device_key d ON d.id = active.device_key_id AND d.tenant_id = active.tenant_id
    LEFT JOIN mp_dist.host_session hs
      ON hs.id = active.host_session_id AND hs.tenant_id = active.tenant_id
       AND hs.host_app_id = active.host_app_id AND hs.user_id = active.user_id
    LEFT JOIN mp_saas.tenant_settings ts ON ts.tenant_id = active.tenant_id;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.read_device_certificate_authority(bytea, timestamptz) FROM PUBLIC;
