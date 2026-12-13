-- Native account visibility follows durable membership, not the presence of a logged-in device.
CREATE OR REPLACE FUNCTION mp_im.read_protocol_user_profile(p_tenant uuid, p_app bigint, p_user bigint)
RETURNS TABLE (nickname text)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT u.nickname
    FROM ab_im.tenant_app_id_mappings a
    JOIN mp_identity.host_app h ON h.id = a.ab_app_id AND h.tenant_id = a.tenant_id
    JOIN public.tenants t ON t.id = a.tenant_id
    JOIN mp_im.user_map m ON m.tenant_id = a.tenant_id AND m.im_user_id = p_user
    JOIN mp_auth.mp_user u ON u.id = m.mp_user_id AND u.tenant_id = m.tenant_id
    WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant
      AND a.tenant_id = p_tenant AND a.app_id = p_app
      AND t.state = 'active' AND h.state = 'active'
      AND u.state = 'active' AND u.deleted_at IS NULL
      AND (
          (u.source = 'host' AND u.host_app_id = h.id)
          OR (u.source = 'native' AND EXISTS (
              SELECT 1 FROM mp_auth.native_user_host k
              WHERE k.tenant_id = p_tenant AND k.host_app_id = h.id
                AND k.user_id = u.id
          ))
      );
$$;

CREATE OR REPLACE FUNCTION mp_im.plain_dm_allowed(p_tenant uuid, p_app bigint, p_sender bigint, p_peer bigint)
RETURNS boolean LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1
        FROM ab_im.tenant_app_id_mappings m
        JOIN mp_im.user_map u ON u.tenant_id = m.tenant_id AND u.im_user_id = p_peer
        JOIN mp_auth.mp_user a ON a.tenant_id = u.tenant_id AND a.id = u.mp_user_id
        WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant
          AND m.tenant_id = p_tenant AND m.app_id = p_app
          AND a.state = 'active' AND a.deleted_at IS NULL
          AND (
              a.host_app_id = m.ab_app_id
              OR EXISTS (
                  SELECT 1 FROM mp_auth.native_user_host k
                  WHERE k.tenant_id = p_tenant AND k.host_app_id = m.ab_app_id
                    AND k.user_id = a.id
              )
          )
          AND NOT EXISTS (
              SELECT 1 FROM ab_im.user_blocked_users b
              WHERE b.tenant_id = p_tenant AND b.app_id = p_app
                AND b.owner_user_id = p_peer AND b.blocked_user_id = p_sender
          )
    );
$$;
