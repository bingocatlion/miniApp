-- Extend public display projection without changing the existing nickname-only function's return type.
CREATE FUNCTION mp_im.read_protocol_user_identity(p_tenant uuid, p_app bigint, p_user bigint)
RETURNS TABLE (username text, nickname text)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT u.username, profile.nickname
    FROM mp_im.read_protocol_user_profile(p_tenant, p_app, p_user) profile
    JOIN mp_im.user_map m ON m.tenant_id = p_tenant AND m.im_user_id = p_user
    JOIN mp_auth.mp_user u ON u.id = m.mp_user_id AND u.tenant_id = m.tenant_id;
$$;

-- This function returns only public fields and mapped subjects visible through the same profile policy.
CREATE FUNCTION mp_im.search_protocol_users(p_tenant uuid, p_app bigint, p_query text, p_limit integer)
RETURNS TABLE (im_user_id bigint, username text, nickname text)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT m.im_user_id, u.username, profile.nickname
    FROM mp_im.user_map m
    JOIN mp_auth.mp_user u ON u.id = m.mp_user_id AND u.tenant_id = m.tenant_id
    CROSS JOIN LATERAL mp_im.read_protocol_user_profile(p_tenant, p_app, m.im_user_id) profile
    WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant
      AND m.tenant_id = p_tenant
      AND length(btrim(p_query)) BETWEEN 3 AND 64 AND p_limit BETWEEN 1 AND 20
      AND (strpos(lower(u.username), lower(btrim(p_query))) > 0
        OR strpos(lower(coalesce(u.nickname, '')), lower(btrim(p_query))) > 0)
    ORDER BY (lower(u.username) = lower(btrim(p_query))) DESC, u.username, m.im_user_id
    LIMIT greatest(0, least(p_limit, 20));
$$;
REVOKE ALL ON FUNCTION mp_im.read_protocol_user_identity(uuid,bigint,bigint) FROM PUBLIC;
REVOKE ALL ON FUNCTION mp_im.search_protocol_users(uuid,bigint,text,integer) FROM PUBLIC;
COMMENT ON FUNCTION mp_im.search_protocol_users(uuid,bigint,text,integer) IS 'Bounded public discovery through the active tenant/application profile policy; query metacharacters are literal.';
