-- Extend the single-digest lookup with only the request data needed for valid credentials.
CREATE FUNCTION mp_dist.lookup_manifest_context(p_hash bytea, p_now timestamptz)
RETURNS TABLE (
  tenant_id uuid, host_app_id uuid, device_key_id uuid, expires_at timestamptz, status text,
  tenant_domain text, tenant_state text, device_hash bytea, platform text
)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT binding.*, tenant.domain::text, tenant.state, device.device_hash::bytea, device.platform
    FROM mp_dist.lookup_manifest_token(p_hash, p_now) AS binding
    LEFT JOIN public.tenants AS tenant
      ON binding.status = 'active' AND tenant.id = binding.tenant_id
    LEFT JOIN mp_auth.device_key AS device
      ON binding.status = 'active' AND device.tenant_id = binding.tenant_id
     AND device.host_app_id = binding.host_app_id AND device.id = binding.device_key_id;
$$;

REVOKE EXECUTE ON FUNCTION mp_dist.lookup_manifest_context(bytea, timestamptz) FROM PUBLIC;
