-- Resolve one requested authority before an anonymous request has a tenant context.
CREATE FUNCTION mp_auth.resolve_oauth_issuer(p_host text, p_base_domain text)
RETURNS TABLE (tenant_id uuid, tenant_state text)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH custom AS (
        SELECT t.id, t.state
        FROM mp_saas.tenant_domain d
        JOIN public.tenants t ON t.id = d.tenant_id
        WHERE d.kind = 'auth_issuer' AND d.state = 'active' AND lower(d.domain) = p_host
    ),
    matches AS (
        SELECT id, state FROM custom
        UNION ALL
        SELECT t.id, t.state
        FROM public.tenants t
        WHERE t.tenant_ref = split_part(p_host, '.', 2)
          AND p_host = 'auth.' || t.tenant_ref || '.' || lower(p_base_domain)
          AND NOT EXISTS (SELECT FROM custom)
          AND NOT EXISTS (
              SELECT FROM mp_saas.tenant_domain d
              WHERE d.tenant_id = t.id AND d.kind = 'auth_issuer' AND d.state = 'active'
          )
    )
    SELECT id, state FROM matches WHERE (SELECT count(*) FROM matches) = 1;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.resolve_oauth_issuer(text, text) FROM PUBLIC;
