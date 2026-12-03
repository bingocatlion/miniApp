-- Restore each mapped tenant's current domain name.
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
        SELECT scoped.*, tenant.domain AS legacy_domain
        FROM scoped
        LEFT JOIN public.tenants tenant ON tenant.id::text = scoped.domain
        WHERE scoped.domain <> '*'
    ), invalid AS (
        SELECT * FROM matched WHERE legacy_domain IS NULL OR legacy_domain IN ('', '*')
    ), rewritten AS (
        UPDATE public.casbin_rule rule
        SET v1 = CASE WHEN matched.ptype IN ('g', 'g2') THEN rule.v1 ELSE matched.legacy_domain END,
            v2 = CASE WHEN matched.ptype IN ('g', 'g2') THEN matched.legacy_domain ELSE rule.v2 END
        FROM matched
        WHERE rule.id = matched.id
          AND NOT EXISTS (SELECT 1 FROM invalid)
    )
    SELECT string_agg(format('%s (%s, %L)', id, ptype, domain), ', ' ORDER BY id)
    INTO invalid_rules FROM invalid;

    IF invalid_rules IS NOT NULL THEN
        RAISE EXCEPTION 'Cannot restore Casbin tenant domains: %', invalid_rules
            USING HINT = 'Repair the reported casbin_rule rows or tenant mappings before rerunning.';
    END IF;
END $$;
