-- Read the platform-stage SLA without opening access to the platform KV table.
CREATE FUNCTION mp_review.platform_sla_hours()
RETURNS int LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT COALESCE((
    SELECT CASE
      WHEN value->>'platform' ~ '^[1-9][0-9]{0,8}$' THEN (value->>'platform')::int
    END
    FROM mp_platform.platform_settings WHERE key = 'review_sla_hours'
  ), 24)
$$;

-- Queue notices for platform staff without exposing their user rows to tenant writers.
CREATE FUNCTION mp_review.queue_platform_review_notice(p_review_id uuid)
RETURNS void LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog AS $$
  INSERT INTO mp_notify.inbox_item (tenant_id, surface, recipient_user_id, kind, title_key, params)
  SELECT r.tenant_id, 'admin', u.id, 'review.submitted', 'review.submitted',
         jsonb_build_object('review_id', r.id, 'version_ref', r.version_id, 'stage', 'platform')
    FROM mp_review.review r
    JOIN mp_miniapp.miniapp_version v
      ON v.id = r.version_id AND v.tenant_id = r.tenant_id AND v.state = 'platform_review'
    CROSS JOIN public.users u
   WHERE r.id = p_review_id
     AND r.tenant_id = nullif(current_setting('ab.tenant_id', true), '')::uuid
     AND r.stage = 'platform' AND r.state = 'pending' AND r.sampled
     AND u.tenant_id = '00000000-0000-0000-0000-000000000000'::uuid
     AND u.account_kind = 'operator' AND u.is_active AND u.deleted_at IS NULL
     AND EXISTS (
         SELECT 1 FROM public.casbin_rule g WHERE g.ptype = 'g'
           AND g.v0 = 'u:' || u.id::text AND g.v1 = 'platform_reviewer' AND g.v2 = '*'
     )
     AND NOT EXISTS (
         SELECT 1 FROM mp_notify.inbox_item i
          WHERE i.tenant_id = r.tenant_id AND i.surface = 'admin' AND i.recipient_user_id = u.id
            AND i.kind = 'review.submitted' AND i.params->>'review_id' = r.id::text
     )
$$;

REVOKE EXECUTE ON FUNCTION mp_review.platform_sla_hours(),
  mp_review.queue_platform_review_notice(uuid) FROM PUBLIC;
