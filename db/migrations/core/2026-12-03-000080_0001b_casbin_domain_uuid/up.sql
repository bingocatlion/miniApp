-- D-3: migrate inherited tenant-domain names without rewriting policy subjects, methods or roles.
LOCK TABLE public.tenants IN SHARE MODE;
LOCK TABLE public.casbin_rule IN SHARE ROW EXCLUSIVE MODE;

DO $$
DECLARE
    invalid_rules text;
BEGIN
    WITH scoped AS (
        SELECT id, ptype,
            CASE WHEN ptype IN ('g', 'g2') THEN v2 ELSE v1 END AS domain
        FROM public.casbin_rule
        WHERE ptype IN ('p', 'g', 'g2')
           OR (ptype = 'meta' AND v0 IN ('domain_title', 'role_title'))
    ), matched AS (
        SELECT scoped.*,
            coalesce(by_id.id, by_name.id) AS tenant_id,
            by_id.id IS NOT NULL AND by_name.id IS NOT NULL AND by_id.id <> by_name.id AS ambiguous
        FROM scoped
        LEFT JOIN public.tenants by_name ON by_name.domain = scoped.domain
        LEFT JOIN public.tenants by_id ON by_id.id = CASE
            WHEN scoped.domain ~* '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
            THEN scoped.domain::uuid END
        WHERE scoped.domain <> '*'
    ), invalid AS (
        SELECT * FROM matched WHERE tenant_id IS NULL OR ambiguous
    ), rewritten AS (
        UPDATE public.casbin_rule rule
        SET v1 = CASE WHEN matched.ptype IN ('g', 'g2') THEN rule.v1 ELSE matched.tenant_id::text END,
            v2 = CASE WHEN matched.ptype IN ('g', 'g2') THEN matched.tenant_id::text ELSE rule.v2 END
        FROM matched
        WHERE rule.id = matched.id AND matched.domain IS DISTINCT FROM matched.tenant_id::text
          AND NOT EXISTS (SELECT 1 FROM invalid)
    )
    SELECT string_agg(format('%s (%s, %L, %s)', id, ptype, domain,
        CASE WHEN ambiguous THEN 'ambiguous' ELSE 'unmapped' END), ', ' ORDER BY id)
    INTO invalid_rules FROM invalid;

    IF invalid_rules IS NOT NULL THEN
        RAISE EXCEPTION 'Cannot migrate Casbin tenant domains: %', invalid_rules
            USING HINT = 'Repair the reported casbin_rule rows or tenant mappings before rerunning.';
    END IF;
END $$;
