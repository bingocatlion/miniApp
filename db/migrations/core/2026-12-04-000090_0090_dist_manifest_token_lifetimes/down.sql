-- Restore the original function bodies before removing their overloads.
CREATE OR REPLACE FUNCTION mp_dist.issue_manifest_token(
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

CREATE OR REPLACE FUNCTION mp_dist.rotate_manifest_token(
  p_tenant uuid, p_host uuid, p_device uuid, p_hash bytea, p_now timestamptz
)
RETURNS timestamptz LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
  expiry timestamptz;
BEGIN
  IF p_tenant IS DISTINCT FROM nullif(current_setting('ab.tenant_id', true), '')::uuid THEN
    RAISE EXCEPTION 'manifest token rotation requires the current tenant' USING ERRCODE = '42501';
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

  expiry := mp_dist.issue_manifest_token(p_tenant, p_host, p_device, p_hash, p_now);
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
     SET expires_at = least(token.expires_at, p_now + interval '168 hours'),
         revoked_at = CASE WHEN previous.recency > 1 THEN p_now ELSE NULL END
    FROM previous
   WHERE token.token_hash = previous.token_hash AND token.revoked_at IS NULL;
  RETURN expiry;
END $$;

DROP FUNCTION mp_dist.rotate_manifest_token(uuid, uuid, uuid, bytea, timestamptz, integer, integer);
DROP FUNCTION mp_dist.issue_manifest_token(uuid, uuid, uuid, bytea, timestamptz, integer);
