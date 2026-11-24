-- Search workers read only projection columns, in paired tenant/document batches.
CREATE FUNCTION mp_search.projection_keys(p_tenant_ids uuid[], p_doc_ids uuid[])
RETURNS TABLE (tenant_id uuid, doc_id uuid)
LANGUAGE plpgsql STABLE SET search_path = pg_catalog AS $$
BEGIN
  IF p_tenant_ids IS NULL OR p_doc_ids IS NULL
      OR cardinality(p_tenant_ids) <> cardinality(p_doc_ids)
      OR cardinality(p_tenant_ids) > 500
      OR array_ndims(p_tenant_ids) > 1 OR array_ndims(p_doc_ids) > 1 THEN
    RAISE EXCEPTION 'search projection requires equally sized key arrays of at most 500 entries'
      USING ERRCODE = '22023';
  END IF;
  RETURN QUERY SELECT DISTINCT k.tenant_id, k.doc_id
    FROM unnest(p_tenant_ids, p_doc_ids) AS k(tenant_id, doc_id)
    WHERE k.tenant_id IS NOT NULL AND k.doc_id IS NOT NULL;
END;
$$;

CREATE FUNCTION mp_search.read_miniapps(p_tenant_ids uuid[], p_doc_ids uuid[])
RETURNS TABLE (
  id uuid, tenant_id uuid, app_id text, app_alias text, org_id uuid, name text,
  description text, category text, tags text[], host_app_ids uuid[], listing text,
  state text, version_name text, version_code bigint, launch_30d bigint,
  updated_at timestamptz, translations jsonb
)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT a.id, a.tenant_id, a.app_id, a.app_alias, a.org_id, a.name, a.description, a.category,
    ARRAY[]::text[],
    ARRAY(SELECT b.host_app_id FROM mp_release.miniapp_host_binding b
      WHERE b.tenant_id = a.tenant_id AND b.miniapp_id = a.id AND b.state = 'approved'
      ORDER BY b.host_app_id),
    a.listing, a.state, v.version_name, r.version_code,
    COALESCE((SELECT SUM((s.metrics->>'launches')::bigint)::bigint
      FROM mp_analytics.daily_snapshot s
      WHERE s.tenant_id = a.tenant_id AND s.miniapp_id = a.id
        AND s.day >= (CURRENT_TIMESTAMP AT TIME ZONE 'UTC')::date - 30
        AND s.day < (CURRENT_TIMESTAMP AT TIME ZONE 'UTC')::date), 0::bigint),
    a.updated_at,
    COALESCE((SELECT jsonb_agg(jsonb_build_object('locale', i.locale, 'name', i.name,
      'description', i.description) ORDER BY i.locale)
      FROM mp_miniapp.miniapp_i18n i WHERE i.miniapp_id = a.id), '[]'::jsonb)
  FROM mp_search.projection_keys(p_tenant_ids, p_doc_ids) k
  JOIN mp_miniapp.miniapp a ON a.tenant_id = k.tenant_id AND a.id = k.doc_id
  LEFT JOIN mp_release.release r ON r.tenant_id = a.tenant_id AND r.miniapp_id = a.id
    AND r.state = 'active' AND r.slot = 'stable'
  LEFT JOIN mp_miniapp.miniapp_version v ON v.tenant_id = a.tenant_id AND v.miniapp_id = a.id
    AND v.id = r.version_id
$$;

CREATE FUNCTION mp_search.read_versions(p_tenant_ids uuid[], p_doc_ids uuid[])
RETURNS TABLE (
  id uuid, tenant_id uuid, miniapp_id uuid, app_id text, app_name text, version_name text,
  state text, submitted_by bigint, submitted_at timestamptz, updated_at timestamptz,
  app_tombstoned boolean
)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT v.id, v.tenant_id, v.miniapp_id, a.app_id, a.name, v.version_name,
    v.state, v.submitted_by, v.submitted_at, v.updated_at, a.state = 'tombstoned'
  FROM mp_search.projection_keys(p_tenant_ids, p_doc_ids) k
  JOIN mp_miniapp.miniapp_version v ON v.tenant_id = k.tenant_id AND v.id = k.doc_id
  JOIN mp_miniapp.miniapp a ON a.tenant_id = v.tenant_id AND a.id = v.miniapp_id
$$;

CREATE FUNCTION mp_search.read_orgs(p_tenant_ids uuid[], p_doc_ids uuid[])
RETURNS TABLE (
  id uuid, tenant_id uuid, org_ref text, name text, state text,
  owner_name text, company text, updated_at timestamptz
)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT o.id, o.tenant_id, o.org_ref, o.name, o.state,
    COALESCE(u.real_name, u.username, '')::text, o.profile->>'company', o.updated_at
  FROM mp_search.projection_keys(p_tenant_ids, p_doc_ids) k
  JOIN mp_developer.developer_org o ON o.tenant_id = k.tenant_id AND o.id = k.doc_id
  LEFT JOIN public.users u ON u.tenant_id = o.tenant_id AND u.id = o.owner_user_id
$$;

REVOKE ALL ON FUNCTION mp_search.projection_keys(uuid[], uuid[]),
  mp_search.read_miniapps(uuid[], uuid[]), mp_search.read_versions(uuid[], uuid[]),
  mp_search.read_orgs(uuid[], uuid[]) FROM PUBLIC;
