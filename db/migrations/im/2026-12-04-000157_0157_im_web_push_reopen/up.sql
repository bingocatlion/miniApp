-- A newer browser session can transfer its device subscription only with the exact previous version.
CREATE FUNCTION mp_im.can_transfer_web_push_session(
    p_tenant uuid, p_app bigint, p_user bigint, p_device bigint,
    p_previous_session uuid, p_session uuid, p_now timestamptz
) RETURNS boolean LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1
        FROM mp_im.read_platform_wire2_device_session(p_tenant, p_session, p_app, p_user, p_device, p_now) live
        JOIN mp_auth.device_key k ON k.tenant_id = p_tenant AND k.id = live.device_key_id AND k.platform = 'web'
        JOIN mp_auth.device_session replacement ON replacement.tenant_id = p_tenant
          AND replacement.im_session_id = p_session AND replacement.device_key_id = k.id
        JOIN mp_auth.device_session previous ON previous.tenant_id = p_tenant
          AND previous.im_session_id = p_previous_session AND previous.device_key_id = k.id
          AND previous.user_id = replacement.user_id AND previous.created_at < replacement.created_at
    );
$$;
REVOKE EXECUTE ON FUNCTION mp_im.can_transfer_web_push_session(uuid,bigint,bigint,bigint,uuid,uuid,timestamptz) FROM PUBLIC;

CREATE OR REPLACE FUNCTION ab_im.bind_web_push_subscription(
    p_tenant uuid, p_app bigint, p_user bigint, p_device bigint, p_session uuid,
    p_previous uuid, p_version uuid, p_sealed bytea
) RETURNS boolean LANGUAGE sql VOLATILE SET search_path = pg_catalog AS $$
    WITH written AS (
        INSERT INTO ab_im.web_push_subscriptions AS current (
            tenant_id, app_id, user_id, device_id, auth_session_id, subscription_version, sealed_subscription
        )
        SELECT p_tenant, p_app, p_user, p_device, p_session, p_version, p_sealed
        WHERE p_sealed IS NOT NULL
          AND EXISTS (SELECT 1 FROM mp_im.read_platform_wire2_device_session(
              p_tenant, p_session, p_app, p_user, p_device, statement_timestamp()))
          AND (p_previous IS NULL OR EXISTS (
              SELECT 1 FROM ab_im.web_push_subscriptions s
              WHERE s.tenant_id = p_tenant AND s.app_id = p_app AND s.user_id = p_user AND s.device_id = p_device
                AND ((s.auth_session_id = p_session AND s.subscription_version IN (p_previous, p_version))
                  OR (s.subscription_version = p_previous AND mp_im.can_transfer_web_push_session(
                      p_tenant, p_app, p_user, p_device, s.auth_session_id, p_session, statement_timestamp())))
          ))
        ON CONFLICT (tenant_id, app_id, user_id, device_id) DO UPDATE SET
            auth_session_id = excluded.auth_session_id,
            subscription_version = excluded.subscription_version,
            sealed_subscription = CASE WHEN current.subscription_version = excluded.subscription_version
                THEN current.sealed_subscription ELSE excluded.sealed_subscription END
        WHERE (current.auth_session_id = p_session AND (
                   (current.subscription_version = p_version AND current.sealed_subscription IS NOT NULL)
                   OR (current.subscription_version = p_previous AND current.subscription_version <> p_version)
               ))
           OR (current.auth_session_id <> p_session AND current.subscription_version <> p_version AND (
                   (p_previous IS NULL AND NOT EXISTS (SELECT 1 FROM mp_im.read_platform_wire2_device_session(
                       p_tenant, current.auth_session_id, p_app, p_user, p_device, statement_timestamp())))
                   OR (current.subscription_version = p_previous AND mp_im.can_transfer_web_push_session(
                       p_tenant, p_app, p_user, p_device, current.auth_session_id, p_session, statement_timestamp()))
               ))
        RETURNING 1
    )
    SELECT EXISTS (SELECT 1 FROM written);
$$;
