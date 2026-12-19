-- Identify just one console account before the request has a tenant RLS context.
CREATE FUNCTION mp_identity.locate_console_account(p_audience text, p_login text, p_host text)
RETURNS TABLE (tenant_id uuid, user_id bigint)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH candidates AS MATERIALIZED (
        SELECT u.tenant_id, u.id AS user_id
          FROM public.users u
         WHERE p_audience = 'mp-dev' AND u.account_kind = 'developer' AND u.deleted_at IS NULL
           AND u.tenant_id <> '00000000-0000-0000-0000-000000000000' AND lower(u.email) = lower(p_login)
        UNION ALL
        SELECT u.tenant_id, u.id AS user_id
          FROM mp_saas.tenant_domain d
          JOIN public.users u ON u.tenant_id = d.tenant_id
         WHERE p_audience = 'mp-tenant' AND u.account_kind = 'tenant_staff' AND u.deleted_at IS NULL
           AND u.tenant_id <> '00000000-0000-0000-0000-000000000000'
           AND d.kind = 'console' AND d.state = 'active'
           AND lower(d.domain) = p_host AND u.username = p_login
        UNION ALL
        SELECT u.tenant_id, u.id AS user_id
          FROM public.users u
         WHERE p_audience = 'mp-ops' AND u.account_kind = 'operator' AND u.deleted_at IS NULL
           AND u.tenant_id = '00000000-0000-0000-0000-000000000000' AND u.username = p_login
        LIMIT 2
    )
    SELECT c.tenant_id, c.user_id FROM candidates c
     WHERE (SELECT count(*) FROM candidates) = 1;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.locate_console_account(text, text, text) FROM PUBLIC;
