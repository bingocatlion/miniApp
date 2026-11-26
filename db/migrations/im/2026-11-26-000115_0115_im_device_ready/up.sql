-- Keep one durable first-sync job per account authorization in the platform queue.
CREATE UNIQUE INDEX uq_async_job_im_device_ready
    ON mp_platform.async_job (tenant_id, (params ->> 'dedup_key'))
    WHERE kind = 'im.device_ready';

-- IM can enqueue this kind without gaining write access to the rest of the platform queue.
CREATE FUNCTION ab_im.enqueue_device_ready(
    p_app_id bigint, p_user_id bigint, p_device_id bigint, p_auth_session_id uuid
)
RETURNS void LANGUAGE plpgsql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    job_tenant uuid := nullif(current_setting('ab.tenant_id', true), '')::uuid;
    first_seen timestamptz;
BEGIN
    SELECT s.first_state_at INTO STRICT first_seen FROM ab_im.im_sync_sessions AS s
    WHERE s.tenant_id = job_tenant AND s.app_id = p_app_id AND s.user_id = p_user_id
      AND s.device_id = p_device_id AND s.auth_session_id = p_auth_session_id
      AND s.first_state_at IS NOT NULL;

    INSERT INTO mp_platform.async_job (tenant_id, kind, params, created_by)
    VALUES (job_tenant, 'im.device_ready', jsonb_build_object(
        'app_id', p_app_id,
        'user_id', p_user_id,
        'device_id', p_device_id,
        'auth_session_id', p_auth_session_id,
        'at_ms', floor(extract(epoch FROM first_seen) * 1000)::bigint,
        'dedup_key', format('device_ready:%s:%s:%s:%s', p_app_id, p_user_id, p_device_id, p_auth_session_id),
        'response_enqueued', false
    ), p_user_id)
    ON CONFLICT (tenant_id, (params ->> 'dedup_key')) WHERE kind = 'im.device_ready' DO NOTHING;
END $$;

-- Make only the exact held job eligible after a successful Wire2 response enters the outbound queue.
CREATE FUNCTION ab_im.release_device_ready(
    p_app_id bigint, p_user_id bigint, p_device_id bigint, p_auth_session_id uuid
)
RETURNS void LANGUAGE sql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    UPDATE mp_platform.async_job AS j
    SET params = jsonb_set(j.params, '{response_enqueued}', 'true'::jsonb)
    WHERE j.kind = 'im.device_ready' AND j.state = 'pending'
      AND j.tenant_id = nullif(current_setting('ab.tenant_id', true), '')::uuid
      AND j.params ->> 'dedup_key' =
          format('device_ready:%s:%s:%s:%s', p_app_id, p_user_id, p_device_id, p_auth_session_id)
      AND j.params -> 'response_enqueued' = 'false'::jsonb;
$$;

REVOKE EXECUTE ON FUNCTION ab_im.enqueue_device_ready(bigint, bigint, bigint, uuid),
    ab_im.release_device_ready(bigint, bigint, bigint, uuid) FROM PUBLIC;
