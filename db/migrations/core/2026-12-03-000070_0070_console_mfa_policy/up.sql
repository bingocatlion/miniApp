-- Return one account's MFA rule within the caller's tenant transaction. The identity
-- role does not need read access to developer membership or tenant settings tables.
CREATE FUNCTION mp_identity.console_mfa_required(p_tenant uuid, p_user bigint)
RETURNS boolean
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH RECURSIVE account AS (
        SELECT u.account_kind, u.mfa_enabled, settings.auth_policy -> 'force_mfa_roles' AS forced_roles
        FROM public.users u
        LEFT JOIN mp_saas.tenant_settings settings ON settings.tenant_id = u.tenant_id
        WHERE u.tenant_id = p_tenant AND u.id = p_user
          AND u.tenant_id::text = current_setting('ab.tenant_id', true)
          AND u.is_active AND u.deleted_at IS NULL
    ), tenant_roles(role) AS (
        SELECT 'u:' || p_user::text FROM account WHERE account_kind = 'tenant_staff'
        UNION
        SELECT rule.v1::text
        FROM tenant_roles role
        JOIN public.casbin_rule rule ON rule.v0 = role.role
        WHERE rule.ptype = 'g' AND rule.v2 = p_tenant::text
    ), developer_roles(role) AS (
        SELECT 'developer_account' FROM account WHERE account_kind = 'developer'
        UNION
        SELECT 'developer_' || member.role
        FROM account
        JOIN mp_developer.developer_member member ON member.user_id = p_user AND member.state = 'active'
        JOIN mp_developer.developer_org org ON org.id = member.org_id
        WHERE account.account_kind = 'developer' AND org.tenant_id = p_tenant AND org.state = 'active'
    )
    SELECT account_kind = 'operator' OR mfa_enabled
        OR EXISTS (
            SELECT 1 FROM tenant_roles
            WHERE role IN ('tenant_owner', 'tenant_admin') OR forced_roles ? role
        )
        OR EXISTS (
            SELECT 1 FROM developer_roles WHERE role = 'developer_owner' OR forced_roles ? role
        )
    FROM account;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.console_mfa_required(uuid, bigint) FROM PUBLIC;
