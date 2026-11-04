-- Expose only the assigned plan's request quota to app roles; do not grant them tenant_plan reads.
CREATE FUNCTION mp_platform.tenant_rate_limit_rpm(p_tenant_id uuid)
RETURNS integer
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog
AS $$
  SELECT COALESCE(
    (
      SELECT plan.rate_limit_rpm
      FROM public.tenants AS tenant
      LEFT JOIN mp_saas.tenant_plan AS plan ON plan.id = tenant.plan_id
      WHERE tenant.id = p_tenant_id
    ),
    600
  )
$$;

REVOKE ALL ON FUNCTION mp_platform.tenant_rate_limit_rpm(uuid) FROM PUBLIC;
