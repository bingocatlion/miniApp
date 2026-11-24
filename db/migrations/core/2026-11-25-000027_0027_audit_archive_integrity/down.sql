-- Keep archive receipts after partition removal as durable evidence of completed retention exports.
CREATE OR REPLACE FUNCTION mp_platform.drop_managed_partition(p_parent regclass, p_child regclass)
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
END $$;

DROP FUNCTION mp_platform.complete_audit_partition_archive(regclass, text, bigint);
DROP FUNCTION mp_platform.read_audit_partition_page(regclass, bigint, timestamptz, integer);

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = 'mp_platform_worker') THEN
    GRANT EXECUTE ON FUNCTION mp_platform.record_audit_partition_archive(regclass, text)
      TO mp_platform_worker;
  END IF;
END $$;
