-- Exposes the current P2P policy for one authenticated tenant and host app.
CREATE FUNCTION mp_im.peer_scope_is_enabled(p_tenant uuid, p_app bigint)
RETURNS boolean
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT nullif(current_setting('ab.tenant_id', true), '')::uuid IS NOT DISTINCT FROM p_tenant
      AND EXISTS (
        SELECT FROM ab_im.tenant_app_id_mappings m
        JOIN mp_identity.host_app h ON h.id = m.ab_app_id AND h.tenant_id = m.tenant_id
        JOIN public.tenants t ON t.id = m.tenant_id
        WHERE m.tenant_id = p_tenant AND m.app_id = p_app AND h.state = 'active' AND t.state = 'active'
      )
      AND NOT EXISTS (
        SELECT FROM mp_saas.tenant_settings s
        WHERE s.tenant_id = p_tenant AND (s.auth_policy -> 'disabled_scopes') ? 'p2p'
      );
$$;
REVOKE EXECUTE ON FUNCTION mp_im.peer_scope_is_enabled(uuid, bigint) FROM PUBLIC;
