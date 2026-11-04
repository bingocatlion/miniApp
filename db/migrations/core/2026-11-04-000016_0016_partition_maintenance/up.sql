-- Narrow SECURITY DEFINER entry points for the partition worker. The worker never gets table ownership or raw DDL.
CREATE TABLE mp_platform.audit_partition_archive (
  partition_name text PRIMARY KEY,
  archive_key text NOT NULL,
  exported_at timestamptz NOT NULL DEFAULT now()
);

CREATE FUNCTION mp_platform.ensure_managed_partition(p_parent regclass, p_start date, p_cadence text)
RETURNS text LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, mp_platform AS $$
DECLARE v_name text;
BEGIN
  IF p_cadence = 'daily' AND p_parent IN ('mp_auth.access_token'::regclass, 'mp_auth.device_session'::regclass) THEN
    v_name := mp_platform.ensure_day_partition(p_parent, p_start);
  ELSIF p_cadence = 'monthly' AND p_parent IN (
    'mp_audit.audit_log'::regclass, 'mp_analytics.analytics_outbox'::regclass,
    'mp_notify.webhook_delivery'::regclass, 'mp_release.release_event'::regclass
  ) THEN
    v_name := mp_platform.ensure_month_partition(p_parent, p_start);
  ELSE
    RAISE EXCEPTION 'partition parent/cadence is not managed';
  END IF;
  RETURN v_name;
END $$;

CREATE FUNCTION mp_platform.audit_retention_days()
RETURNS integer LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, mp_platform AS $$
  SELECT COALESCE(MAX(audit_retention_days), 365)::integer FROM mp_saas.tenant_plan
$$;

CREATE FUNCTION mp_platform.analytics_partition_is_expired(p_child regclass, p_cutoff timestamptz)
RETURNS boolean LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, mp_platform AS $$
DECLARE v_name text; v_start date; v_end date;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits
                 WHERE inhparent = 'mp_analytics.analytics_outbox'::regclass AND inhrelid = p_child) THEN
    RAISE EXCEPTION 'analytics partition is not a child of analytics_outbox';
  END IF;
  SELECT relname INTO v_name FROM pg_catalog.pg_class WHERE oid = p_child;
  v_start := to_date(substring(v_name FROM '_p([0-9]{6})$'), 'YYYYMM');
  v_end := (v_start + interval '1 month')::date;
  RETURN v_end::timestamptz <= p_cutoff AND NOT EXISTS (
    SELECT 1 FROM mp_analytics.analytics_outbox
    WHERE created_at >= v_start::timestamptz AND created_at < v_end::timestamptz
      AND (flushed_at IS NULL OR flushed_at > p_cutoff)
  );
END $$;

CREATE FUNCTION mp_platform.record_audit_partition_archive(p_child regclass, p_archive_key text)
RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, mp_platform AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits
                 WHERE inhparent = 'mp_audit.audit_log'::regclass AND inhrelid = p_child)
     OR p_archive_key NOT LIKE 'archive/audit/%' OR length(p_archive_key) <= length('archive/audit/') THEN
    RAISE EXCEPTION 'invalid audit archive receipt';
  END IF;
  INSERT INTO mp_platform.audit_partition_archive(partition_name, archive_key)
  VALUES (p_child::text, p_archive_key)
  ON CONFLICT (partition_name) DO UPDATE SET archive_key = EXCLUDED.archive_key, exported_at = now();
END $$;

CREATE FUNCTION mp_platform.drop_managed_partition(p_parent regclass, p_child regclass)
RETURNS void LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, mp_platform AS $$
BEGIN
  IF p_parent NOT IN (
    'mp_auth.access_token'::regclass, 'mp_auth.device_session'::regclass,
    'mp_audit.audit_log'::regclass, 'mp_analytics.analytics_outbox'::regclass,
    'mp_notify.webhook_delivery'::regclass
  ) OR NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits WHERE inhparent = p_parent AND inhrelid = p_child) THEN
    RAISE EXCEPTION 'partition parent/child is not managed';
  END IF;
  IF p_parent = 'mp_audit.audit_log'::regclass AND NOT EXISTS (
    SELECT 1 FROM mp_platform.audit_partition_archive WHERE partition_name = p_child::text
  ) THEN
    RAISE EXCEPTION 'audit partition has no successful archive receipt';
  END IF;
  EXECUTE format('DROP TABLE %s', p_child);
  IF p_parent = 'mp_audit.audit_log'::regclass THEN
    DELETE FROM mp_platform.audit_partition_archive WHERE partition_name = p_child::text;
  END IF;
END $$;
