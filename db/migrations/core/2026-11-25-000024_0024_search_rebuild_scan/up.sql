-- Enumerate tenant document IDs without granting the rebuild worker source-table access.
CREATE FUNCTION mp_search.scan_rebuild_keys(
  p_tenant_id uuid, p_index text, p_after uuid, p_limit integer
)
RETURNS TABLE (doc_id uuid)
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
  IF p_tenant_id IS NULL OR p_index IS NULL OR p_limit IS NULL
      OR p_limit NOT BETWEEN 1 AND 500 THEN
    RAISE EXCEPTION 'search rebuild requires a tenant, index, and page size from 1 to 500'
      USING ERRCODE = '22023';
  END IF;

  CASE p_index
    WHEN 'miniapps' THEN
      RETURN QUERY SELECT m.id FROM mp_miniapp.miniapp m
        WHERE m.tenant_id = p_tenant_id AND (p_after IS NULL OR m.id > p_after)
        ORDER BY m.id LIMIT p_limit;
    WHEN 'versions' THEN
      RETURN QUERY SELECT v.id FROM mp_miniapp.miniapp_version v
        WHERE v.tenant_id = p_tenant_id AND (p_after IS NULL OR v.id > p_after)
        ORDER BY v.id LIMIT p_limit;
    WHEN 'orgs' THEN
      RETURN QUERY SELECT o.id FROM mp_developer.developer_org o
        WHERE o.tenant_id = p_tenant_id AND (p_after IS NULL OR o.id > p_after)
        ORDER BY o.id LIMIT p_limit;
    ELSE
      RAISE EXCEPTION 'unsupported search rebuild index' USING ERRCODE = '22023';
  END CASE;
END;
$$;

REVOKE ALL ON FUNCTION mp_search.scan_rebuild_keys(uuid, text, uuid, integer) FROM PUBLIC;
