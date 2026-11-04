DROP FUNCTION IF EXISTS mp_platform.drop_managed_partition(regclass, regclass);
DROP FUNCTION IF EXISTS mp_platform.record_audit_partition_archive(regclass, text);
DROP FUNCTION IF EXISTS mp_platform.analytics_partition_is_expired(regclass, timestamptz);
DROP FUNCTION IF EXISTS mp_platform.audit_retention_days();
DROP FUNCTION IF EXISTS mp_platform.ensure_managed_partition(regclass, date, text);
DROP TABLE IF EXISTS mp_platform.audit_partition_archive;
