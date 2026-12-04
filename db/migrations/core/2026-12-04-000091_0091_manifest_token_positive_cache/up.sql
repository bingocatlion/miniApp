-- Confirm a positive lookup hint against the current credential and authority in one join.
CREATE FUNCTION mp_dist.confirm_manifest_context(
  p_hash bytea, p_tenant uuid, p_host uuid, p_device uuid, p_expiry timestamptz, p_now timestamptz
)
RETURNS TABLE (tenant_domain text, tenant_state text, device_hash bytea, platform text)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT tenant.domain::text, tenant.state, device.device_hash::bytea, device.platform
    FROM mp_dist.manifest_token AS token
    JOIN mp_identity.host_app AS host
      ON host.tenant_id = token.tenant_id AND host.id = token.host_app_id AND host.state = 'active'
    JOIN mp_auth.device_key AS device
      ON device.tenant_id = token.tenant_id AND device.host_app_id = token.host_app_id
     AND device.id = token.device_key_id AND device.state = 'active'
    JOIN public.tenants AS tenant ON tenant.id = token.tenant_id
   WHERE token.token_hash = p_hash AND token.tenant_id = p_tenant
     AND token.host_app_id = p_host AND token.device_key_id = p_device
     AND token.expires_at = p_expiry AND token.expires_at > p_now AND token.revoked_at IS NULL;
$$;

REVOKE EXECUTE ON FUNCTION mp_dist.confirm_manifest_context(
  bytea, uuid, uuid, uuid, timestamptz, timestamptz
) FROM PUBLIC;
