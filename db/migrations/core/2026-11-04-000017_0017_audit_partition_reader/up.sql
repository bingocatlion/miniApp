-- Bounded cross-tenant audit reads are exposed only through the platform worker role.
CREATE FUNCTION mp_platform.read_audit_partition_page(p_child regclass, p_after_id bigint, p_limit integer)
RETURNS SETOF jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, mp_platform AS $$
BEGIN
  IF p_limit < 1 OR p_limit > 5000 OR NOT EXISTS (
    SELECT 1 FROM pg_catalog.pg_inherits
    WHERE inhparent = 'mp_audit.audit_log'::regclass AND inhrelid = p_child
  ) THEN
    RAISE EXCEPTION 'invalid audit partition page request';
  END IF;
  RETURN QUERY EXECUTE format(
    'SELECT to_jsonb(a) FROM %s AS a WHERE a.id > $1 ORDER BY a.id LIMIT $2', p_child
  ) USING p_after_id, p_limit;
END $$;
