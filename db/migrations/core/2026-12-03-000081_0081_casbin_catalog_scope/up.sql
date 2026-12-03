-- Keep the original subject only on rows converted by this migration.
ALTER TABLE public.casbin_rule ADD COLUMN legacy_subject varchar(128);

UPDATE public.casbin_rule
SET legacy_subject = v0, v0 = 'u:' || v0
WHERE ptype = 'g' AND v0 ~ '^(0|-?[1-9][0-9]{0,18})$';

-- Expose only the tenant IDs needed for catalog initialization.
CREATE FUNCTION mp_identity.casbin_catalog_tenants(p_after uuid, p_limit bigint)
RETURNS TABLE (tenant_id uuid)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT tenant.id
    FROM public.tenants tenant
    WHERE current_setting('ab.tenant_id', true) = '00000000-0000-0000-0000-000000000000'
      AND tenant.id > p_after AND tenant.state <> 'tombstoned'
    ORDER BY tenant.id
    LIMIT least(greatest(p_limit, 0), 1000);
$$;
REVOKE EXECUTE ON FUNCTION mp_identity.casbin_catalog_tenants(uuid, bigint) FROM PUBLIC;
