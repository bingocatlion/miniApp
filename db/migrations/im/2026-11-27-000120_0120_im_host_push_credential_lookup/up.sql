-- Resolve one provider for the IM caller's current tenant and protocol app.
CREATE FUNCTION mp_im.read_host_push_credential(p_tenant uuid, p_app bigint, p_provider text)
RETURNS TABLE (host_app_id uuid, active boolean, revision bigint, credential_enc bytea)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT h.id,
           coalesce(h.state = 'active' AND t.state = 'active', false),
           c.revision,
           c.credential_enc
    FROM ab_im.tenant_app_id_mappings AS m
    LEFT JOIN mp_identity.host_app AS h ON h.tenant_id = m.tenant_id AND h.id = m.ab_app_id
    LEFT JOIN public.tenants AS t ON t.id = h.tenant_id
    LEFT JOIN mp_identity.push_credential AS c ON c.host_app_id = h.id AND c.provider = p_provider
        AND h.state = 'active' AND t.state = 'active'
    WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant
      AND m.tenant_id = p_tenant AND m.app_id = p_app
      AND p_provider IN ('apns', 'fcm', 'harmony');
$$;
REVOKE ALL ON FUNCTION mp_im.read_host_push_credential(uuid,bigint,text) FROM PUBLIC;
