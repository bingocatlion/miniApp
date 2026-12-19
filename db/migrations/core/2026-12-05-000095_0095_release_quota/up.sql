-- Restrict publication to the current tenant's plan and cumulative usage decision.
CREATE FUNCTION mp_release.storage_quota_allows(p_tenant_id uuid)
RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT quota.storage_quota_gb >= 0 AND COALESCE(
        (SELECT ledger.used::numeric
           FROM mp_saas.quota_usage ledger
          WHERE ledger.tenant_id = tenant.id AND ledger.quota = 'storage_bytes'
            AND ledger.period = DATE '1970-01-01'),
        (SELECT COALESCE(SUM(artifact.size_bytes),0)
           FROM mp_miniapp.package_artifact artifact WHERE artifact.tenant_id = tenant.id)
        + (SELECT COALESCE(SUM(files.used_bytes),0)
             FROM mp_file.file_quota_usage files WHERE files.tenant_id = tenant.id)
    ) BETWEEN 0 AND quota.storage_quota_gb::numeric * 1073741824
      FROM public.tenants tenant
      JOIN LATERAL (
          SELECT plan.storage_quota_gb
            FROM mp_saas.tenant_plan plan
           WHERE plan.id = tenant.plan_id OR (tenant.plan_id IS NULL AND plan.is_default)
           ORDER BY plan.id LIMIT 1
      ) quota ON true
     WHERE tenant.id = p_tenant_id
       AND p_tenant_id = NULLIF(current_setting('ab.tenant_id', true), '')::uuid
$$;

REVOKE ALL ON FUNCTION mp_release.storage_quota_allows(uuid) FROM PUBLIC;
