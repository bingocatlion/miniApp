-- Analytics workers need retention days without cross-domain tenant or plan row reads.
CREATE FUNCTION mp_analytics.retention_plans(p_tenant_ids uuid[])
RETURNS TABLE (tenant_id uuid, retention_days integer)
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
  WITH requested AS (
    SELECT DISTINCT id FROM unnest(p_tenant_ids) AS input(id)
    UNION ALL
    SELECT id FROM public.tenants WHERE p_tenant_ids IS NULL
  ), default_plan AS (
    SELECT p.analytics_retention_days FROM mp_saas.tenant_plan p
    WHERE p.is_default ORDER BY p.id LIMIT 1
  )
  SELECT requested.id, COALESCE(assigned.analytics_retention_days,
    (SELECT analytics_retention_days FROM default_plan), 90)
  FROM requested
  LEFT JOIN public.tenants t ON t.id = requested.id
  LEFT JOIN mp_saas.tenant_plan assigned ON assigned.id = t.plan_id
$$;

REVOKE ALL ON FUNCTION mp_analytics.retention_plans(uuid[]) FROM PUBLIC;
