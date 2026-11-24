-- The partition primary key includes created_at, so equal IDs can span pages.
CREATE FUNCTION mp_platform.read_audit_partition_page(
  p_child regclass, p_after_id bigint, p_after_created_at timestamptz, p_limit integer
)
RETURNS SETOF jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, mp_platform AS $$
BEGIN
  IF p_limit IS NULL OR p_limit NOT BETWEEN 1 AND 5000
     OR (p_after_id IS NULL) <> (p_after_created_at IS NULL)
     OR NOT EXISTS (
       SELECT 1 FROM pg_catalog.pg_inherits
       WHERE inhparent = 'mp_audit.audit_log'::regclass AND inhrelid = p_child
     ) THEN
    RAISE EXCEPTION 'invalid audit partition page request';
  END IF;
  IF p_after_id IS NULL THEN
    RETURN QUERY EXECUTE format(
      'SELECT to_jsonb(a) FROM %s AS a ORDER BY id, created_at LIMIT $1', p_child
    ) USING p_limit;
  ELSE
    RETURN QUERY EXECUTE format(
      'SELECT to_jsonb(a) FROM %s AS a WHERE (id, created_at) > ($1, $2)
       ORDER BY id, created_at LIMIT $3', p_child
    ) USING p_after_id, p_after_created_at, p_limit;
  END IF;
END $$;

-- Once the object exists, serialize maintenance and stop writes to this child before checking it.
-- In normal operation audit rows can only be appended, so any late write increases the count.
CREATE FUNCTION mp_platform.complete_audit_partition_archive(
  p_child regclass, p_archive_key text, p_exported_rows bigint
)
RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, mp_platform
SET lock_timeout = '2s' AS $$
DECLARE
  v_name text;
  v_count bigint;
BEGIN
  -- The count after the child lock must see rows committed since the lease check.
  IF current_setting('transaction_isolation') <> 'read committed' THEN
    RAISE EXCEPTION 'audit archive completion requires read committed isolation';
  END IF;
  LOCK TABLE ONLY mp_audit.audit_log IN SHARE UPDATE EXCLUSIVE MODE;
  SELECT c.relname INTO v_name
    FROM pg_catalog.pg_inherits i JOIN pg_catalog.pg_class c ON c.oid = i.inhrelid
    WHERE i.inhparent = 'mp_audit.audit_log'::regclass AND i.inhrelid = p_child;
  IF v_name IS NULL OR v_name !~ '^audit_log_p[0-9]{6}$'
     OR p_archive_key IS NULL
     OR p_archive_key !~ ('^archive/audit/' || v_name || '-[0-9a-f]{32}[.]parquet$')
     OR p_exported_rows IS NULL OR p_exported_rows < 0 THEN
    RAISE EXCEPTION 'invalid audit archive completion request';
  END IF;

  EXECUTE format('LOCK TABLE %s IN SHARE MODE', p_child);
  EXECUTE format('SELECT count(*) FROM %s', p_child) INTO v_count;
  IF v_count <> p_exported_rows THEN
    RAISE EXCEPTION 'audit partition changed during export' USING ERRCODE = '40001';
  END IF;
  PERFORM mp_platform.record_audit_partition_archive(p_child, p_archive_key);
  EXECUTE format('DROP TABLE %s', p_child);
END $$;

REVOKE EXECUTE ON FUNCTION
  mp_platform.read_audit_partition_page(regclass, bigint, timestamptz, integer),
  mp_platform.complete_audit_partition_archive(regclass, text, bigint)
FROM PUBLIC;

-- Upgrade databases may already grant the legacy receipt function to the worker.
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = 'mp_platform_worker') THEN
    REVOKE EXECUTE ON FUNCTION mp_platform.record_audit_partition_archive(regclass, text)
      FROM mp_platform_worker;
  END IF;
END $$;

-- Audit partitions can only be dropped by atomic archive finalization.
CREATE OR REPLACE FUNCTION mp_platform.drop_managed_partition(p_parent regclass, p_child regclass)
RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, mp_platform AS $$
BEGIN
  IF p_parent NOT IN (
    'mp_auth.access_token'::regclass, 'mp_auth.device_session'::regclass,
    'mp_analytics.analytics_outbox'::regclass, 'mp_notify.webhook_delivery'::regclass
  ) OR NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits WHERE inhparent = p_parent AND inhrelid = p_child) THEN
    RAISE EXCEPTION 'partition parent/child is not managed';
  END IF;
  EXECUTE format('DROP TABLE %s', p_child);
END $$;
