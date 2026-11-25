-- A monotonic order distinguishes tokens issued at the same clock instant.
-- Tokens already in the table retain their existing timestamp order.
CREATE SEQUENCE mp_dist.manifest_token_issue_order AS bigint;
ALTER TABLE mp_dist.manifest_token ADD COLUMN issue_order bigint;
ALTER SEQUENCE mp_dist.manifest_token_issue_order OWNED BY mp_dist.manifest_token.issue_order;
ALTER TABLE mp_dist.manifest_token ALTER COLUMN issue_order
  SET DEFAULT nextval('mp_dist.manifest_token_issue_order'::regclass);

CREATE FUNCTION mp_dist.rotate_manifest_token(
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

REVOKE EXECUTE ON FUNCTION mp_dist.rotate_manifest_token(uuid, uuid, uuid, bytea, timestamptz) FROM PUBLIC;

-- Resolve just one opaque digest before the caller knows the tenant for RLS.
CREATE FUNCTION mp_dist.lookup_manifest_token(p_hash bytea, p_now timestamptz)
RETURNS TABLE (tenant_id uuid, host_app_id uuid, device_key_id uuid, expires_at timestamptz, status text)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT token.tenant_id, token.host_app_id, token.device_key_id, token.expires_at,
    CASE
      WHEN token.revoked_at IS NOT NULL THEN 'revoked'
      WHEN token.expires_at <= p_now THEN 'expired'
      WHEN device.id IS NULL OR host.id IS NULL THEN 'host_mismatch'
      WHEN device.state = 'revoked' THEN 'device_revoked'
      WHEN host.state <> 'active' THEN 'host_suspended'
      ELSE 'active'
    END
    FROM mp_dist.manifest_token AS token
    LEFT JOIN mp_identity.host_app AS host
      ON host.tenant_id = token.tenant_id AND host.id = token.host_app_id
    LEFT JOIN mp_auth.device_key AS device
      ON device.tenant_id = token.tenant_id AND device.host_app_id = token.host_app_id
      AND device.id = token.device_key_id
   WHERE token.token_hash = p_hash;
$$;

REVOKE EXECUTE ON FUNCTION mp_dist.lookup_manifest_token(bytea, timestamptz) FROM PUBLIC;
