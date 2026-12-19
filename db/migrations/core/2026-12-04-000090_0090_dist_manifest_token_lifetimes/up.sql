-- Accept the deployment's lifetime policy without changing the authority or lock order.
CREATE FUNCTION mp_dist.issue_manifest_token(
  p_tenant uuid, p_host uuid, p_device uuid, p_hash bytea, p_issued_at timestamptz,
  p_ttl_days integer
)
RETURNS timestamptz LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
  expiry timestamptz;
BEGIN
  IF p_tenant IS DISTINCT FROM nullif(current_setting('ab.tenant_id', true), '')::uuid THEN
    RAISE EXCEPTION 'manifest token issuance requires the current tenant' USING ERRCODE = '42501';
  END IF;

  IF p_ttl_days NOT BETWEEN 1 AND 65535 THEN
    RAISE EXCEPTION 'invalid manifest token lifetime' USING ERRCODE = '22023';
  END IF;
  expiry := p_issued_at + make_interval(hours => p_ttl_days * 24);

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

CREATE FUNCTION mp_dist.rotate_manifest_token(
  p_tenant uuid, p_host uuid, p_device uuid, p_hash bytea, p_now timestamptz,
  p_ttl_days integer, p_overlap_days integer
)
RETURNS timestamptz LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
  expiry timestamptz;
BEGIN
  IF p_tenant IS DISTINCT FROM nullif(current_setting('ab.tenant_id', true), '')::uuid THEN
    RAISE EXCEPTION 'manifest token rotation requires the current tenant' USING ERRCODE = '42501';
  END IF;

  IF p_overlap_days NOT BETWEEN 0 AND 65535 THEN
    RAISE EXCEPTION 'invalid manifest token overlap' USING ERRCODE = '22023';
  END IF;

  -- Match the issuance lock order, taking an exclusive device lock to serialize rotations.
  PERFORM 1 FROM mp_identity.host_app
   WHERE tenant_id = p_tenant AND id = p_host AND state = 'active'
   FOR SHARE;
  IF NOT FOUND THEN RETURN NULL; END IF;

  PERFORM 1 FROM mp_auth.device_key
   WHERE tenant_id = p_tenant AND host_app_id = p_host AND id = p_device AND state = 'active'
   FOR NO KEY UPDATE;
  IF NOT FOUND THEN RETURN NULL; END IF;

  expiry := mp_dist.issue_manifest_token(p_tenant, p_host, p_device, p_hash, p_now, p_ttl_days);
  IF expiry IS NULL THEN RETURN NULL; END IF;

  WITH previous AS (
    SELECT token_hash, row_number() OVER (
      ORDER BY issue_order DESC NULLS LAST, created_at DESC, token_hash DESC
    ) AS recency
      FROM mp_dist.manifest_token
     WHERE tenant_id = p_tenant AND host_app_id = p_host AND device_key_id = p_device
       AND revoked_at IS NULL AND token_hash <> p_hash
  )
  UPDATE mp_dist.manifest_token AS token
     SET expires_at = least(token.expires_at, p_now + make_interval(hours => p_overlap_days * 24)),
         revoked_at = CASE WHEN previous.recency > 1 THEN p_now ELSE NULL END
    FROM previous
   WHERE token.token_hash = previous.token_hash AND token.revoked_at IS NULL;
  RETURN expiry;
END $$;

-- Keep deployed callers on their original defaults during a rolling upgrade.
CREATE OR REPLACE FUNCTION mp_dist.issue_manifest_token(
  p_tenant uuid, p_host uuid, p_device uuid, p_hash bytea, p_issued_at timestamptz
)
RETURNS timestamptz LANGUAGE sql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT mp_dist.issue_manifest_token(p_tenant, p_host, p_device, p_hash, p_issued_at, 30);
$$;

CREATE OR REPLACE FUNCTION mp_dist.rotate_manifest_token(
  p_tenant uuid, p_host uuid, p_device uuid, p_hash bytea, p_now timestamptz
)
RETURNS timestamptz LANGUAGE sql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT mp_dist.rotate_manifest_token(p_tenant, p_host, p_device, p_hash, p_now, 30, 7);
$$;

REVOKE EXECUTE ON FUNCTION mp_dist.issue_manifest_token(uuid, uuid, uuid, bytea, timestamptz, integer),
  mp_dist.rotate_manifest_token(uuid, uuid, uuid, bytea, timestamptz, integer, integer) FROM PUBLIC;
