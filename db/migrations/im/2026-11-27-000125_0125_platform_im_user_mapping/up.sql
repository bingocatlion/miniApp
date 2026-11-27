-- Use the existing protocol allocator storage for one global platform-user range.
CREATE FUNCTION mp_im.allocate_protocol_user(p_tenant uuid, p_subject uuid)
RETURNS bigint LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    mapped_tenant uuid;
    mapped_id bigint;
    candidate bigint;
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant THEN
        RAISE EXCEPTION 'IM user allocation scope mismatch' USING ERRCODE = '42501';
    END IF;

    -- Hold the authoritative subject and tenant stable through allocation.
    PERFORM 1
    FROM mp_auth.mp_user u
    JOIN public.tenants t ON t.id = u.tenant_id
    WHERE u.tenant_id = p_tenant AND u.id = p_subject
      AND u.state = 'active' AND u.deleted_at IS NULL AND t.state = 'active'
    FOR SHARE OF u, t;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;

    PERFORM pg_advisory_xact_lock(hashtextextended('mp_im.user_map:' || p_subject::text, 0));
    SELECT tenant_id, im_user_id INTO mapped_tenant, mapped_id
    FROM mp_im.user_map WHERE mp_user_id = p_subject;
    IF FOUND THEN
        IF mapped_tenant <> p_tenant THEN
            RAISE EXCEPTION 'IM user allocation scope mismatch' USING ERRCODE = '42501';
        END IF;
        RETURN mapped_id;
    END IF;

    LOOP
        -- Start in the upper half of the 40-bit protocol user ID range.
        INSERT INTO ab_im.protocol_id_allocators AS allocator
            (app_id, peer_type, next_id, min_id, max_id)
        VALUES (0, 'platform_user', 549755813889, 549755813888, 1099511627775)
        ON CONFLICT (app_id, peer_type) DO UPDATE SET
            next_id = allocator.next_id + 1,
            updated_at = now()
        WHERE allocator.next_id <= allocator.max_id
        RETURNING next_id - 1 INTO candidate;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'IM platform user ID range exhausted' USING ERRCODE = '22003';
        END IF;
        CONTINUE WHEN EXISTS (SELECT 1 FROM public.users WHERE id = candidate)
                   OR EXISTS (SELECT 1 FROM mp_im.miniapp_bot WHERE im_user_id = candidate);

        INSERT INTO mp_im.user_map (mp_user_id, tenant_id, im_user_id)
        VALUES (p_subject, p_tenant, candidate)
        ON CONFLICT DO NOTHING
        RETURNING im_user_id INTO mapped_id;
        IF FOUND THEN
            RETURN mapped_id;
        END IF;

        SELECT tenant_id, im_user_id INTO mapped_tenant, mapped_id
        FROM mp_im.user_map WHERE mp_user_id = p_subject;
        IF FOUND THEN
            IF mapped_tenant <> p_tenant THEN
                RAISE EXCEPTION 'IM user allocation scope mismatch' USING ERRCODE = '42501';
            END IF;
            RETURN mapped_id;
        END IF;
    END LOOP;
END;
$$;

REVOKE ALL ON FUNCTION mp_im.allocate_protocol_user(uuid, uuid) FROM PUBLIC;

-- Serve the current display name from the platform subject, scoped to an active IM host.
CREATE FUNCTION mp_im.read_protocol_user_profile(p_tenant uuid, p_app bigint, p_user bigint)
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
              SELECT 1 FROM mp_auth.device_key k
              WHERE k.tenant_id = p_tenant AND k.host_app_id = h.id
                AND k.user_id = u.id AND k.state = 'active'
          ))
      );
$$;

REVOKE ALL ON FUNCTION mp_im.read_protocol_user_profile(uuid, bigint, bigint) FROM PUBLIC;
