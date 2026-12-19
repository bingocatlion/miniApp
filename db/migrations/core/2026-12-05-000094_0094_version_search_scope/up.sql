-- Support console version lookups by the parent application's organization.
CREATE FUNCTION mp_search.read_versions_with_scope(p_tenant_ids uuid[], p_doc_ids uuid[])
RETURNS TABLE (
  id uuid, tenant_id uuid, miniapp_id uuid, org_id uuid, app_id text, app_name text, version_name text,
  version_code bigint, state text, submitted_by bigint, submitted_at timestamptz, updated_at timestamptz,
  app_tombstoned boolean
)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
  WITH keys AS MATERIALIZED (
    SELECT tenant_id, doc_id FROM mp_search.projection_keys(p_tenant_ids, p_doc_ids)
  ), release_codes AS (
    SELECT r.tenant_id, r.version_id, max(r.version_code) AS version_code
    FROM mp_release.release r JOIN keys k ON r.tenant_id = k.tenant_id AND r.version_id = k.doc_id
    GROUP BY r.tenant_id, r.version_id
  )
  SELECT v.id, v.tenant_id, v.miniapp_id, a.org_id, a.app_id, a.name, v.version_name,
    r.version_code,
    v.state, v.submitted_by, v.submitted_at, v.updated_at, a.state = 'tombstoned'
  FROM keys k
  JOIN mp_miniapp.miniapp_version v ON v.tenant_id = k.tenant_id AND v.id = k.doc_id
  JOIN mp_miniapp.miniapp a ON a.tenant_id = v.tenant_id AND a.id = v.miniapp_id
  LEFT JOIN release_codes r ON r.tenant_id = v.tenant_id AND r.version_id = v.id
$$;

REVOKE ALL ON FUNCTION mp_search.read_versions_with_scope(uuid[], uuid[]) FROM PUBLIC;
