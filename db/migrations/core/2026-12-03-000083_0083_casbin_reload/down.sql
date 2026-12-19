DROP TRIGGER casbin_revision_truncate ON public.casbin_rule;
DROP TRIGGER casbin_revision_delete ON public.casbin_rule;
DROP TRIGGER casbin_revision_update ON public.casbin_rule;
DROP TRIGGER casbin_revision_insert ON public.casbin_rule;
DROP FUNCTION mp_identity.advance_casbin_policy_revision();
DROP TABLE mp_identity.casbin_policy_revision;
