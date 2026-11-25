-- The distribution role can resolve one presented host key before a tenant is authenticated.
CREATE FUNCTION mp_dist.lookup_host_signing_key(p_host_key text, p_now timestamptz)
RETURNS TABLE (
  id uuid, host_app_id uuid, host_key text, environment text, state text,
  expires_at timestamptz, last_used_at timestamptz, tenant_id uuid,
  tenant_domain text, tenant_state text, host_state text, sign_key_enc bytea
)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT k.id, k.host_app_id, k.host_key, k.environment::text, k.state,
         k.expires_at, k.last_used_at, h.tenant_id,
         t.domain::text, t.state, h.state, k.sign_key_enc
    FROM mp_identity.host_app_key AS k
    JOIN mp_identity.host_app AS h ON h.id = k.host_app_id
    JOIN public.tenants AS t ON t.id = h.tenant_id
   WHERE k.host_key = p_host_key
     AND k.state IN ('active', 'rotating')
     AND (k.expires_at > p_now OR (k.state = 'active' AND k.expires_at IS NULL))
     AND h.state <> 'tombstoned';
$$;

REVOKE EXECUTE ON FUNCTION mp_dist.lookup_host_signing_key(text, timestamptz) FROM PUBLIC;
