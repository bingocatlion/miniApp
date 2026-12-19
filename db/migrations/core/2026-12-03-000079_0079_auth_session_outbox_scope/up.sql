-- Legacy outbox reads and lease acknowledgements supply an app and exact session or event ID.
CREATE FUNCTION mp_identity.locate_auth_session_outbox(p_app bigint, p_id uuid, p_is_event boolean)
RETURNS TABLE(tenant_id uuid)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT DISTINCT event.tenant_id
    FROM public.auth_session_outbox event
    WHERE current_setting('ab.tenant_id', true) = '00000000-0000-0000-0000-000000000000'
      AND event.app_id = p_app
      AND ((p_is_event AND event.event_id = p_id) OR (NOT p_is_event AND event.auth_session_id = p_id))
    LIMIT 2;
$$;

-- The platform worker may claim due rows without direct cross-tenant UPDATE privileges.
CREATE FUNCTION mp_identity.claim_auth_session_outbox(p_owner text, p_now bigint, p_expiry bigint, p_limit bigint)
RETURNS SETOF public.auth_session_outbox
LANGUAGE sql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH due AS MATERIALIZED (
        SELECT event.tenant_id, event.app_id, event.event_id
        FROM public.auth_session_outbox event
        WHERE current_setting('ab.tenant_id', true) = '00000000-0000-0000-0000-000000000000'
          AND btrim(p_owner) <> '' AND p_limit > 0 AND p_expiry >= p_now
          AND ((event.status = 'pending' AND event.next_attempt_at_ms <= p_now)
               OR (event.status = 'leased' AND event.lease_expires_at_ms <= p_now))
        ORDER BY event.created_at_ms, event.event_id
        LIMIT p_limit FOR UPDATE SKIP LOCKED
    ), claimed AS (
        UPDATE public.auth_session_outbox event
        SET status = 'leased', lease_owner = p_owner, lease_token = gen_random_uuid(), lease_expires_at_ms = p_expiry
        FROM due
        WHERE event.tenant_id = due.tenant_id AND event.app_id = due.app_id AND event.event_id = due.event_id
        RETURNING event.*
    )
    SELECT * FROM claimed ORDER BY created_at_ms, event_id;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.locate_auth_session_outbox(bigint, uuid, boolean),
    mp_identity.claim_auth_session_outbox(text, bigint, bigint, bigint) FROM PUBLIC;
