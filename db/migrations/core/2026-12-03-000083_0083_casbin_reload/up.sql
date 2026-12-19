-- Track committed policy changes including in-place updates that preserve count and max(id).
CREATE TABLE mp_identity.casbin_policy_revision (
    singleton boolean PRIMARY KEY CHECK (singleton),
    revision bigint NOT NULL
);
INSERT INTO mp_identity.casbin_policy_revision VALUES (true, 0);

CREATE FUNCTION mp_identity.advance_casbin_policy_revision()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF TG_OP <> 'TRUNCATE' THEN
        IF NOT EXISTS (SELECT 1 FROM casbin_changed) THEN
            RETURN NULL;
        END IF;
    END IF;
    UPDATE mp_identity.casbin_policy_revision SET revision = revision + 1 WHERE singleton;
    RETURN NULL;
END $$;
REVOKE EXECUTE ON FUNCTION mp_identity.advance_casbin_policy_revision() FROM PUBLIC;

CREATE TRIGGER casbin_revision_insert AFTER INSERT ON public.casbin_rule
    REFERENCING NEW TABLE AS casbin_changed
    FOR EACH STATEMENT EXECUTE FUNCTION mp_identity.advance_casbin_policy_revision();
CREATE TRIGGER casbin_revision_update AFTER UPDATE ON public.casbin_rule
    REFERENCING NEW TABLE AS casbin_changed
    FOR EACH STATEMENT EXECUTE FUNCTION mp_identity.advance_casbin_policy_revision();
CREATE TRIGGER casbin_revision_delete AFTER DELETE ON public.casbin_rule
    REFERENCING OLD TABLE AS casbin_changed
    FOR EACH STATEMENT EXECUTE FUNCTION mp_identity.advance_casbin_policy_revision();
CREATE TRIGGER casbin_revision_truncate AFTER TRUNCATE ON public.casbin_rule
    FOR EACH STATEMENT EXECUTE FUNCTION mp_identity.advance_casbin_policy_revision();
