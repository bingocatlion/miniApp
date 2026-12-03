DROP TRIGGER revoke_disabled_account_sessions ON public.users;
DROP FUNCTION mp_identity.revoke_disabled_account_sessions();

-- Persisted revocations remain in effect on rollback.
