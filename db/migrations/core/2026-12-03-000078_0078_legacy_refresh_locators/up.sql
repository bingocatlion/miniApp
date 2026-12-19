-- Legacy hash and prefix callers have no tenant until the credential is located.
CREATE FUNCTION mp_identity.locate_legacy_refresh(p_value text, p_prefix_match boolean)
RETURNS TABLE(tenant_id uuid, token_hash text)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT s.tenant_id, s.token_hash::text
    FROM public.auth_refresh_sessions s
    WHERE current_setting('ab.tenant_id', true) = '00000000-0000-0000-0000-000000000000'
      AND ((NOT p_prefix_match AND s.token_hash = p_value)
           OR (p_prefix_match AND (s.token_prefix = p_value
               OR left(s.token_hash, length(p_value)) = p_value)))
    LIMIT 2;
$$;

-- Legacy user-wide revocation follows the core account; old orphan sessions must be unambiguous.
CREATE FUNCTION mp_identity.locate_legacy_refresh_user(p_user_id bigint)
RETURNS TABLE(tenant_id uuid)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH account AS MATERIALIZED (
        SELECT u.tenant_id FROM public.users u WHERE u.id = p_user_id
    ), candidate AS (
        SELECT a.tenant_id FROM account a
        UNION ALL
        SELECT DISTINCT s.tenant_id FROM public.auth_refresh_sessions s
        WHERE s.user_id = p_user_id AND NOT EXISTS (SELECT 1 FROM account)
    )
    SELECT c.tenant_id FROM candidate c
    WHERE current_setting('ab.tenant_id', true) = '00000000-0000-0000-0000-000000000000'
    LIMIT 2;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.locate_legacy_refresh(text, boolean),
    mp_identity.locate_legacy_refresh_user(bigint) FROM PUBLIC;
