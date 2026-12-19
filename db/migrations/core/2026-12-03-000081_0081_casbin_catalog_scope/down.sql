DROP FUNCTION mp_identity.casbin_catalog_tenants(uuid, bigint);

UPDATE public.casbin_rule
SET v0 = legacy_subject
WHERE ptype = 'g' AND legacy_subject IS NOT NULL AND v0 = 'u:' || legacy_subject;

ALTER TABLE public.casbin_rule DROP COLUMN legacy_subject;
