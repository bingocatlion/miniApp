-- A distribution login can issue tokens without writes to identity or device rows.
CREATE FUNCTION mp_dist.issue_manifest_token(
  p_tenant uuid, p_host uuid, p_device uuid, p_hash bytea, p_issued_at timestamptz
)
RETURNS timestamptz LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
  expiry timestamptz := p_issued_at + interval '720 hours';
BEGIN
  IF p_tenant IS DISTINCT FROM nullif(current_setting('ab.tenant_id', true), '')::uuid THEN
    RAISE EXCEPTION 'manifest token issuance requires the current tenant' USING ERRCODE = '42501';
  END IF;

  -- Serialize with host suspension and device revocation or key replacement until commit.
  PERFORM 1 FROM mp_identity.host_app
   WHERE tenant_id = p_tenant AND id = p_host AND state = 'active'
   FOR SHARE;
  IF NOT FOUND THEN RETURN NULL; END IF;

  PERFORM 1 FROM mp_auth.device_key
   WHERE tenant_id = p_tenant AND host_app_id = p_host AND id = p_device AND state = 'active'
   FOR SHARE;
  IF NOT FOUND THEN RETURN NULL; END IF;

  INSERT INTO mp_dist.manifest_token (token_hash, tenant_id, host_app_id, device_key_id, created_at, expires_at)
  VALUES (p_hash, p_tenant, p_host, p_device, p_issued_at, expiry);
  RETURN expiry;
END $$;

REVOKE EXECUTE ON FUNCTION mp_dist.issue_manifest_token(uuid, uuid, uuid, bytea, timestamptz) FROM PUBLIC;
