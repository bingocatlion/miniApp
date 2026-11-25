-- Discover the user before taking the user, session and device locks in that order.
CREATE FUNCTION mp_auth.find_host_user_session(
    p_tenant_id uuid, p_host_app_id uuid, p_token_hash bytea, p_session_id uuid, p_now timestamptz
) RETURNS TABLE (id uuid, user_id uuid)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT hs.id, hs.user_id
    FROM mp_dist.host_session hs
    JOIN mp_auth.mp_user u
      ON u.id = hs.user_id AND u.tenant_id = hs.tenant_id AND u.host_app_id = hs.host_app_id
        AND u.host_user_id = hs.host_user_id AND u.source = 'host' AND u.state = 'active'
    WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant_id
      AND hs.tenant_id = p_tenant_id AND hs.host_app_id = p_host_app_id AND hs.expires_at > p_now
      AND ((p_session_id IS NULL AND octet_length(p_token_hash) = 32 AND hs.token_hash = p_token_hash)
        OR (p_token_hash IS NULL AND hs.id = p_session_id));
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.find_host_user_session(uuid, uuid, bytea, uuid, timestamptz)
FROM PUBLIC;

-- Delete only the authenticated host's sessions for one mapped end user.
CREATE FUNCTION mp_auth.delete_host_user_sessions(
    p_tenant_id uuid, p_host_app_id uuid, p_user_id uuid
) RETURNS bigint LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    deleted bigint;
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant_id THEN
        RAISE EXCEPTION 'host session revocation scope mismatch' USING ERRCODE = '42501';
    END IF;
    DELETE FROM mp_dist.host_session hs
    USING mp_auth.mp_user u, mp_identity.host_app h
    WHERE hs.tenant_id = p_tenant_id AND hs.host_app_id = p_host_app_id AND hs.user_id = p_user_id
      AND u.id = hs.user_id AND u.tenant_id = hs.tenant_id AND u.host_app_id = hs.host_app_id
      AND u.source = 'host' AND h.id = hs.host_app_id AND h.tenant_id = hs.tenant_id
      AND h.state = 'active' AND h.user_source = 'host';
    GET DIAGNOSTICS deleted = ROW_COUNT;
    RETURN deleted;
END;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.delete_host_user_sessions(uuid, uuid, uuid) FROM PUBLIC;
