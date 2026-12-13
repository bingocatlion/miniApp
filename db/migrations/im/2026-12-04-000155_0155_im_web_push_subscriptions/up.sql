-- A browser subscription belongs to the exact device session that enabled it.
CREATE TABLE ab_im.web_push_subscriptions (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL CHECK (app_id > 0),
    user_id bigint NOT NULL CHECK (user_id > 0),
    device_id bigint NOT NULL CHECK (device_id > 0),
    auth_session_id uuid NOT NULL,
    subscription_version uuid NOT NULL CHECK (subscription_version <> '00000000-0000-0000-0000-000000000000'),
    sealed_subscription bytea CHECK (octet_length(sealed_subscription) BETWEEN 28 AND 4096),
    PRIMARY KEY (tenant_id, app_id, user_id, device_id)
);

COMMENT ON COLUMN ab_im.web_push_subscriptions.sealed_subscription IS
    'Application-encrypted browser subscription. NULL preserves the version after disablement.';

-- A repeat of the same operation leaves its ciphertext intact. Mutations compare the previous fence.
CREATE FUNCTION ab_im.bind_web_push_subscription(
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
              WHERE s.tenant_id = p_tenant AND s.app_id = p_app AND s.user_id = p_user
                AND s.device_id = p_device AND s.auth_session_id = p_session
                AND s.subscription_version IN (p_previous, p_version)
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
           OR (current.auth_session_id <> p_session AND p_previous IS NULL
               AND current.subscription_version <> p_version
               AND NOT EXISTS (SELECT 1 FROM mp_im.read_platform_wire2_device_session(
                   p_tenant, current.auth_session_id, p_app, p_user, p_device, statement_timestamp())))
        RETURNING 1
    )
    SELECT EXISTS (SELECT 1 FROM written);
$$;

-- Retains the version tombstone so a delayed duplicate cannot enable this subscription again.
CREATE FUNCTION ab_im.retire_web_push_subscription(
    p_tenant uuid, p_app bigint, p_user bigint, p_device bigint, p_version uuid
) RETURNS boolean LANGUAGE sql VOLATILE STRICT SET search_path = pg_catalog AS $$
    WITH retired AS (
        UPDATE ab_im.web_push_subscriptions s SET sealed_subscription = NULL
        WHERE s.tenant_id = p_tenant AND s.app_id = p_app AND s.user_id = p_user
          AND s.device_id = p_device AND s.subscription_version = p_version
          AND p_tenant = nullif(current_setting('ab.tenant_id', true), '')::uuid
        RETURNING 1
    )
    SELECT EXISTS (SELECT 1 FROM retired);
$$;

-- For sending and retrying, a later login on the same device never revives an earlier binding.
CREATE FUNCTION ab_im.active_web_push_subscriptions(p_tenant uuid, p_app bigint, p_user bigint)
RETURNS TABLE (device_id bigint, auth_session_id uuid, subscription_version uuid, sealed_subscription bytea)
LANGUAGE sql STABLE STRICT SET search_path = pg_catalog AS $$
    SELECT s.device_id, s.auth_session_id, s.subscription_version, s.sealed_subscription
    FROM ab_im.web_push_subscriptions s
    WHERE s.tenant_id = p_tenant AND s.app_id = p_app AND s.user_id = p_user
      AND p_tenant = nullif(current_setting('ab.tenant_id', true), '')::uuid
      AND s.sealed_subscription IS NOT NULL
      AND EXISTS (SELECT 1 FROM mp_im.read_platform_wire2_device_session(
          p_tenant, s.auth_session_id, p_app, p_user, s.device_id, statement_timestamp()));
$$;

REVOKE EXECUTE ON FUNCTION ab_im.bind_web_push_subscription(uuid,bigint,bigint,bigint,uuid,uuid,uuid,bytea),
    ab_im.retire_web_push_subscription(uuid,bigint,bigint,bigint,uuid),
    ab_im.active_web_push_subscriptions(uuid,bigint,bigint) FROM PUBLIC;
