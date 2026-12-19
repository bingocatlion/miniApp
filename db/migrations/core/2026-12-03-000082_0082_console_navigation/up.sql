-- A verified console account can read its profile projection without grants on organization tables.
CREATE FUNCTION mp_identity.console_navigation_profile(
    p_tenant uuid, p_user bigint, p_public_id uuid, p_kind text
)
RETURNS TABLE (username text, orgs jsonb, i18n_override_etag text)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT account.username::text,
        CASE WHEN account.account_kind = 'developer' THEN coalesce((
            SELECT jsonb_agg(jsonb_build_object(
                'org_ref', org.org_ref, 'name', org.name, 'my_role', member.role
            ) ORDER BY org.name, org.org_ref)
            FROM mp_developer.developer_member member
            JOIN mp_developer.developer_org org ON org.id = member.org_id
            WHERE member.user_id = account.id AND member.state = 'active'
              AND org.tenant_id = account.tenant_id AND org.state = 'active'
        ), '[]'::jsonb) ELSE '[]'::jsonb END,
        CASE WHEN account.account_kind = 'tenant_staff' THEN
            encode(sha256(convert_to(coalesce((
                SELECT jsonb_agg(jsonb_build_array(entry.locale, entry.key, entry.value)
                    ORDER BY entry.locale, entry.key)::text
                FROM mp_saas.tenant_i18n_override entry
                WHERE entry.tenant_id = account.tenant_id
            ), '[]'), 'UTF8')), 'hex')
        END
    FROM public.users account
    WHERE account.id = p_user AND account.tenant_id = p_tenant
      AND account.public_id = p_public_id AND account.account_kind = p_kind
      AND account.is_active AND account.deleted_at IS NULL
      AND account.tenant_id::text = current_setting('ab.tenant_id', true);
$$;
REVOKE EXECUTE ON FUNCTION mp_identity.console_navigation_profile(uuid, bigint, uuid, text) FROM PUBLIC;
