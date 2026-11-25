ALTER TABLE mp_auth.mp_user ADD COLUMN avatar_url text;

-- Auth may write a host token for its own active mapped user without broad distribution writes.
CREATE FUNCTION mp_auth.issue_host_user_session(
    p_tenant_id uuid, p_host_app_id uuid, p_user_id uuid, p_token_hash bytea,
    p_created_at timestamptz, p_expires_at timestamptz
) RETURNS boolean LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant_id THEN
        RAISE EXCEPTION 'host session issuance scope mismatch' USING ERRCODE = '42501';
    END IF;

    INSERT INTO mp_dist.host_session
        (tenant_id, host_app_id, user_id, host_user_id, token_hash, created_at, expires_at)
    SELECT u.tenant_id, h.id, u.id, u.host_user_id, p_token_hash, p_created_at, p_expires_at
    FROM mp_auth.mp_user u
    JOIN mp_identity.host_app h ON h.id = u.host_app_id AND h.tenant_id = u.tenant_id
    JOIN public.tenants t ON t.id = u.tenant_id
    WHERE u.tenant_id = p_tenant_id AND h.id = p_host_app_id AND u.id = p_user_id
      AND t.state = 'active' AND h.state = 'active' AND h.user_source = 'host'
      AND u.state = 'active' AND u.source = 'host' AND u.host_user_id IS NOT NULL
      AND octet_length(p_token_hash) = 32
      AND p_expires_at > p_created_at AND p_expires_at <= p_created_at + interval '720 hours';
    RETURN FOUND;
END;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.issue_host_user_session(uuid, uuid, uuid, bytea, timestamptz, timestamptz)
FROM PUBLIC;
