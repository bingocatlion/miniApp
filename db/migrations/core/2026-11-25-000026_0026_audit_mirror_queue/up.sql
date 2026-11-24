-- Queue a pointer to an existing audit row without granting domain writers access to other jobs.
CREATE FUNCTION mp_audit.enqueue_mirror(p_tenant uuid, p_id bigint, p_created_at timestamptz, p_backend text)
RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
  IF p_backend IS NULL OR p_backend NOT IN ('file', 'quickwit') THEN
    RAISE EXCEPTION 'invalid audit mirror backend' USING ERRCODE = '22023';
  END IF;
  IF p_tenant IS NULL OR p_tenant IS DISTINCT FROM nullif(current_setting('ab.tenant_id', true), '')::uuid
     OR NOT EXISTS (
       SELECT 1 FROM mp_audit.audit_log
        WHERE tenant_id = p_tenant AND id = p_id AND created_at = p_created_at
     ) THEN
    RAISE EXCEPTION 'audit row is unavailable in the current tenant' USING ERRCODE = '42501';
  END IF;

  INSERT INTO mp_platform.async_job (tenant_id, kind, params)
  VALUES (p_tenant, 'audit.mirror', jsonb_build_object(
    'backend', p_backend, 'audit_id', p_id, 'audit_created_at', p_created_at
  ));
END $$;

REVOKE EXECUTE ON FUNCTION mp_audit.enqueue_mirror(uuid, bigint, timestamptz, text) FROM PUBLIC;
