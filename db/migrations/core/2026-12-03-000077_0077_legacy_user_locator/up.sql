-- A legacy ID or an unambiguous exact username locates a tenant without returning credentials.
CREATE FUNCTION mp_identity.locate_legacy_user(p_id bigint, p_username text)
RETURNS TABLE (tenant_id uuid, user_id bigint)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH candidates AS MATERIALIZED (
        SELECT u.tenant_id, u.id AS user_id
        FROM public.users u
        WHERE current_setting('ab.tenant_id', true) = '00000000-0000-0000-0000-000000000000'
          AND ((p_username IS NULL AND u.id = p_id)
               OR (p_id IS NULL AND u.username = p_username AND u.deleted_at IS NULL))
        LIMIT 2
    )
    SELECT c.tenant_id, c.user_id FROM candidates c
    WHERE (SELECT count(*) FROM candidates) = 1;
$$;

-- Legacy rename checks global conflicts from the target account's tenant transaction.
CREATE FUNCTION mp_identity.legacy_username_taken(p_id bigint, p_username text)
RETURNS boolean
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.users other
        WHERE other.username = p_username AND other.id <> p_id AND other.deleted_at IS NULL
    )
    FROM public.users target
    WHERE target.id = p_id AND target.deleted_at IS NULL
      AND target.tenant_id::text = current_setting('ab.tenant_id', true);
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.locate_legacy_user(bigint, text),
    mp_identity.legacy_username_taken(bigint, text) FROM PUBLIC;
