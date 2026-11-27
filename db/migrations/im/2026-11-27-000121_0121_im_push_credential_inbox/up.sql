-- One notice per active assignee, host, provider and credential revision.
CREATE UNIQUE INDEX uq_im_push_credential_inbox_revision
ON mp_notify.inbox_item (
    tenant_id, recipient_user_id, (params->>'host_ref'),
    (params->>'provider'), (params->>'revision')
)
WHERE surface = 'tenant' AND kind = 'im.push_credential_rejected';

-- The caller supplies the host and revision selected before sending the provider request.
CREATE FUNCTION mp_im.enqueue_host_push_credential_alert(
    p_tenant uuid, p_app bigint, p_host uuid, p_provider text, p_revision bigint
)
RETURNS bigint LANGUAGE sql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH target AS MATERIALIZED (
        SELECT h.id, h.tenant_id, h.host_ref
        FROM ab_im.tenant_app_id_mappings AS m
        JOIN mp_identity.host_app AS h
          ON h.id = m.ab_app_id AND h.tenant_id = m.tenant_id
        JOIN public.tenants AS t ON t.id = h.tenant_id
        JOIN mp_identity.push_credential AS c ON c.host_app_id = h.id
        WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant
          AND m.tenant_id = p_tenant AND m.app_id = p_app AND h.id = p_host
          AND t.state = 'active' AND h.state = 'active'
          AND c.provider = p_provider AND c.revision = p_revision
          AND c.credential_enc IS NOT NULL
          AND p_provider IN ('apns', 'fcm', 'harmony')
        FOR SHARE OF c
    ), inserted AS (
        INSERT INTO mp_notify.inbox_item (tenant_id, surface, recipient_user_id, kind, title_key, params)
        SELECT target.tenant_id, 'tenant', a.user_id, 'im.push_credential_rejected',
               'notify.im.push_credential_rejected',
               jsonb_build_object('host_ref', target.host_ref, 'provider', p_provider, 'revision', p_revision)
        FROM target
        JOIN mp_identity.host_app_admin AS a ON a.host_app_id = target.id
        JOIN public.users AS u ON u.id = a.user_id AND u.tenant_id = target.tenant_id
        WHERE u.is_active AND u.deleted_at IS NULL
        ORDER BY a.user_id LIMIT 500
        ON CONFLICT (tenant_id, recipient_user_id, (params->>'host_ref'),
                    (params->>'provider'), (params->>'revision'))
            WHERE surface = 'tenant' AND kind = 'im.push_credential_rejected'
        DO NOTHING
        RETURNING 1
    )
    SELECT count(*) FROM inserted;
$$;
REVOKE ALL ON FUNCTION mp_im.enqueue_host_push_credential_alert(uuid,bigint,uuid,text,bigint) FROM PUBLIC;
