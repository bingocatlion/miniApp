ALTER TABLE mp_auth.device_key ADD COLUMN bound_host_session_id uuid
    REFERENCES mp_dist.host_session(id) ON DELETE SET NULL;
CREATE INDEX ix_active_device_host_session ON mp_auth.device_key (bound_host_session_id)
    WHERE bound_host_session_id IS NOT NULL;

-- Preserve a verifiable active host association for devices issued before the binding was explicit.
UPDATE mp_auth.device_key d
SET bound_host_session_id = (
    SELECT hs.id
    FROM mp_auth.device_session s
    JOIN mp_dist.host_session hs ON hs.id = s.host_session_id AND hs.tenant_id = s.tenant_id
        AND hs.user_id = s.user_id
    WHERE s.device_key_id = d.id AND s.tenant_id = d.tenant_id AND s.user_id = d.user_id
      AND hs.host_app_id = d.host_app_id AND hs.expires_at > now() AND s.revoked_at IS NULL
    ORDER BY s.created_at DESC, hs.id DESC LIMIT 1
)
FROM mp_auth.mp_user u
WHERE d.state = 'active' AND u.id = d.user_id AND u.tenant_id = d.tenant_id
  AND u.host_app_id = d.host_app_id AND u.source = 'host' AND u.state = 'active';

-- A signed host may resolve one token hash or renew its device's stored session association.
CREATE FUNCTION mp_auth.lock_host_user_session(
    p_tenant_id uuid, p_host_app_id uuid, p_token_hash bytea, p_session_id uuid, p_now timestamptz
) RETURNS TABLE (id uuid, user_id uuid)
LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT hs.id, hs.user_id
    FROM mp_dist.host_session hs
    JOIN mp_auth.mp_user u
      ON u.id = hs.user_id AND u.tenant_id = hs.tenant_id AND u.host_app_id = hs.host_app_id
        AND u.host_user_id = hs.host_user_id AND u.source = 'host' AND u.state = 'active'
    WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant_id
      AND hs.tenant_id = p_tenant_id AND hs.host_app_id = p_host_app_id AND hs.expires_at > p_now
      AND ((p_session_id IS NULL AND octet_length(p_token_hash) = 32 AND hs.token_hash = p_token_hash)
        OR (p_token_hash IS NULL AND hs.id = p_session_id))
    FOR SHARE OF hs;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.lock_host_user_session(uuid, uuid, bytea, uuid, timestamptz)
FROM PUBLIC;
