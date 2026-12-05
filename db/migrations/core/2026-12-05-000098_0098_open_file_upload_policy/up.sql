-- Expose file limits and the MIME allowlist only within the caller's tenant transaction.
CREATE FUNCTION mp_file.open_upload_policy(p_tenant_id uuid, p_miniapp_id uuid)
RETURNS TABLE(max_file_mb integer, file_quota_gb integer, used_bytes bigint,
              content_types jsonb, scope_available boolean)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT plan.max_file_mb, plan.file_quota_gb, coalesce(usage.used_bytes, 0),
           (SELECT value FROM mp_platform.platform_settings WHERE key = 'file_content_types'),
           EXISTS (SELECT FROM mp_auth.scope_catalog scope
                   WHERE scope.scope = 'file.write' AND NOT scope.deprecated
                     AND (CASE scope.min_auth_tier WHEN 'basic' THEN 1 WHEN 'standard' THEN 2
                                                  WHEN 'enterprise' THEN 3 ELSE 4 END)
                         <= (CASE plan.auth_tier WHEN 'enterprise' THEN 3 WHEN 'standard' THEN 2 ELSE 1 END))
      FROM public.tenants tenant
      JOIN mp_miniapp.miniapp app ON app.tenant_id = tenant.id AND app.id = p_miniapp_id
      JOIN LATERAL (
          SELECT p.max_file_mb, p.file_quota_gb, p.auth_tier
            FROM mp_saas.tenant_plan p
           WHERE p.id = tenant.plan_id OR (tenant.plan_id IS NULL AND p.is_default)
           ORDER BY p.id LIMIT 1
      ) plan ON true
      LEFT JOIN mp_file.file_quota_usage usage ON usage.tenant_id = tenant.id AND usage.miniapp_id = app.id
     WHERE tenant.id = p_tenant_id AND tenant.state = 'active'
       AND p_tenant_id = nullif(current_setting('ab.tenant_id', true), '')::uuid
$$;

REVOKE ALL ON FUNCTION mp_file.open_upload_policy(uuid, uuid) FROM PUBLIC;
