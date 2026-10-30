-- 0006_mp_review (db/schema.md §7).
CREATE SCHEMA mp_review;
CREATE TABLE mp_review.review (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, version_id uuid NOT NULL REFERENCES mp_miniapp.miniapp_version(id),
  stage text NOT NULL CHECK (stage IN ('tenant','platform')), sampled boolean NOT NULL DEFAULT false,
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','claimed','approved','rejected','withdrawn','expired')),
  claimed_by bigint, claimed_at timestamptz, decided_by bigint, decided_at timestamptz, reason text, checklist jsonb NOT NULL DEFAULT '{}',
  due_at timestamptz NOT NULL, revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (version_id, stage));
CREATE INDEX ix_review_queue ON mp_review.review(tenant_id, stage, state, due_at);
CREATE TABLE mp_review.review_template (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid, name text NOT NULL, checklist jsonb NOT NULL, is_default boolean NOT NULL DEFAULT false,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());

-- decided_by <> version.submitted_by (service layer + this trigger). SECURITY DEFINER: the lookup of the version
-- row runs as the owner, so mp_review_app needs no grant on mp_miniapp.
CREATE FUNCTION mp_review.review_no_self()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
  IF NEW.decided_by IS NOT NULL AND EXISTS (
       SELECT 1 FROM mp_miniapp.miniapp_version v WHERE v.id = NEW.version_id AND v.submitted_by = NEW.decided_by) THEN
    RAISE EXCEPTION 'review decided_by must differ from the version submitter' USING ERRCODE = 'check_violation',
      CONSTRAINT = 'trg_review_no_self';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER trg_review_no_self BEFORE INSERT OR UPDATE OF decided_by, version_id ON mp_review.review
  FOR EACH ROW EXECUTE FUNCTION mp_review.review_no_self();
SELECT mp_platform.install_touch_triggers('mp_review');
