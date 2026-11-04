-- PostgreSQL grants EXECUTE on new functions to PUBLIC by default. Remove that default access before serving traffic.
REVOKE EXECUTE ON FUNCTION mp_platform.ensure_managed_partition(regclass, date, text),
  mp_platform.audit_retention_days(),
  mp_platform.analytics_partition_is_expired(regclass, timestamptz),
  mp_platform.record_audit_partition_archive(regclass, text),
  mp_platform.read_audit_partition_page(regclass, bigint, integer),
  mp_platform.drop_managed_partition(regclass, regclass)
FROM PUBLIC;
