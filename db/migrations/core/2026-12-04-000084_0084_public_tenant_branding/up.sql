-- Narrow public profile projection for an active tenant console domain, before tenant RLS is bound.
CREATE FUNCTION mp_identity.public_tenant_branding(p_domain text)
RETURNS TABLE (
    tenant_id uuid, name text, primary_color text, default_locale text, locales text[],
    issuer_host text, logo_bucket text, logo_key text
)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT tenant.id,
           coalesce(nullif(btrim(settings.branding->>'app_name'), ''), tenant.name::text),
           coalesce(settings.branding->>'primary_color', ''),
           tenant.default_locale,
           tenant.locales,
           issuer.domain,
           logo.bucket::text,
           logo.file_id::text
    FROM mp_saas.tenant_domain console
    JOIN public.tenants tenant ON tenant.id = console.tenant_id AND tenant.state = 'active'
    LEFT JOIN LATERAL (
        SELECT p.branding, p.auth_tier
        FROM mp_saas.tenant_plan p
        WHERE p.id = tenant.plan_id OR (tenant.plan_id IS NULL AND p.is_default)
        ORDER BY p.id LIMIT 1
    ) plan ON true
    LEFT JOIN mp_saas.tenant_settings settings ON settings.tenant_id = tenant.id AND plan.branding
    LEFT JOIN LATERAL (
        SELECT d.domain FROM mp_saas.tenant_domain d
        WHERE d.tenant_id = tenant.id AND d.kind = 'auth_issuer' AND d.state = 'active'
        ORDER BY d.domain LIMIT 1
    ) issuer ON plan.auth_tier = 'enterprise'
    LEFT JOIN public.files logo ON logo.tenant_id = tenant.id
      AND logo.id = CASE WHEN settings.branding->>'logo_file_id' ~ '^[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}$'
                         THEN (settings.branding->>'logo_file_id')::uuid END
      AND logo.scope = 'platform' AND logo.encrypt_type = 'none' AND logo.upload_status = 'completed'
      AND logo.deleted_at IS NULL AND logo.mime_type IN ('image/png','image/jpeg','image/webp','image/gif','image/x-icon','image/vnd.microsoft.icon')
    WHERE console.domain = p_domain AND console.kind = 'console' AND console.state = 'active';
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.public_tenant_branding(text) FROM PUBLIC;
