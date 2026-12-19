-- Platform uploads have an app subject. Keep the legacy uploader and MD5 requirements for other scopes.
ALTER TABLE public.files
    ALTER COLUMN uploader_id DROP NOT NULL,
    ALTER COLUMN md5_hash DROP NOT NULL,
    ADD CONSTRAINT ck_files_legacy_identity CHECK (
        (uploader_id IS NOT NULL AND md5_hash IS NOT NULL)
        OR (scope = 'miniapp_user' AND app_id IS NOT NULL)
    );

-- Called after reserving the per-app bytes and before committing the same file transaction.
CREATE FUNCTION mp_file.reserve_tenant_storage(p_tenant_id uuid, p_verified_size bigint)
RETURNS boolean
LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH allowance AS (
        SELECT plan.storage_quota_gb::numeric * 1073741824 AS max_bytes
          FROM public.tenants tenant
          JOIN LATERAL (
              SELECT p.storage_quota_gb FROM mp_saas.tenant_plan p
               WHERE p.id = tenant.plan_id OR (tenant.plan_id IS NULL AND p.is_default)
               ORDER BY p.id LIMIT 1
          ) plan ON true
         WHERE tenant.id = p_tenant_id AND tenant.state = 'active'
           AND p_tenant_id = nullif(current_setting('ab.tenant_id', true), '')::uuid
           AND p_verified_size > 0
    ), observed AS (
        SELECT coalesce((SELECT sum(size_bytes) FROM mp_miniapp.package_artifact
                          WHERE tenant_id = p_tenant_id), 0)
             + coalesce((SELECT sum(used_bytes) FROM mp_file.file_quota_usage
                          WHERE tenant_id = p_tenant_id), 0) AS used
    ), reserved AS (
        INSERT INTO mp_saas.quota_usage AS ledger (tenant_id, quota, period, used)
        SELECT p_tenant_id, 'storage_bytes', DATE '1970-01-01', observed.used::bigint
          FROM allowance, observed
         WHERE observed.used BETWEEN p_verified_size AND allowance.max_bytes
        ON CONFLICT (tenant_id, quota, period) DO UPDATE
           SET used = greatest(ledger.used::numeric + p_verified_size, excluded.used)::bigint
         WHERE ledger.used >= 0
           AND greatest(ledger.used::numeric + p_verified_size, excluded.used)
               <= (SELECT max_bytes FROM allowance)
        RETURNING 1
    )
    SELECT EXISTS (SELECT FROM reserved)
$$;

REVOKE ALL ON FUNCTION mp_file.reserve_tenant_storage(uuid, bigint) FROM PUBLIC;
