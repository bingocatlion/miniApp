-- S4-C02 (P2-IM, 2026-10-27): roles, grants and row-level security for ab_im (ADR-0005 option B, detailed-design
-- db/roles.sql + rls.sql restricted to the IM schema so crates/backend is self-contained).
--  * ab_im_app: single writer of ab_im (DML only); ab_im_worker: cross-tenant background jobs (p_worker_all);
--    ab_im_readonly / ab_ops_readonly: readers. All NOLOGIN; login users are granted membership by IaC.
--  * Every ab_im table with a NOT NULL tenant_id gets p_tenant_isolation: rows are visible/writable only when the
--    transaction tenant (SET LOCAL ab.tenant_id, TenantTx) equals tenant_id; unset tenant = no rows (fail closed).
--  * Table owners (the migrator, and the superuser test role) bypass RLS; FORCE is not used.
-- Idempotent.
-- Roles, membership and role defaults are cluster-wide: databases migrated concurrently (parallel test databases,
-- several environments on one cluster) race on them, so each step runs only when missing and tolerates a
-- concurrent creator (duplicate_object / unique_violation / "tuple concurrently updated").
DO $$
DECLARE r text;
BEGIN
  FOREACH r IN ARRAY ARRAY['ab_im_app', 'ab_im_worker', 'ab_im_readonly', 'ab_ops_readonly'] LOOP
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = r) THEN
      BEGIN
        EXECUTE format('CREATE ROLE %I NOLOGIN', r);
      EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL;
      END;
    END IF;
  END LOOP;
  IF NOT pg_has_role('ab_im_worker', 'ab_im_app', 'MEMBER') THEN
    BEGIN
      GRANT ab_im_app TO ab_im_worker;
    EXCEPTION WHEN duplicate_object OR unique_violation OR internal_error THEN NULL;
    END;
  END IF;
  FOREACH r IN ARRAY ARRAY['ab_im_app', 'ab_im_worker'] LOOP
    IF NOT EXISTS (SELECT 1 FROM pg_db_role_setting s JOIN pg_roles ro ON ro.oid = s.setrole
                    WHERE s.setdatabase = 0 AND ro.rolname = r AND 'search_path=ab_im, public' = ANY (s.setconfig)) THEN
      BEGIN
        EXECUTE format('ALTER ROLE %I SET search_path = ab_im, public', r);
      EXCEPTION WHEN unique_violation OR internal_error THEN NULL;
      END;
    END IF;
  END LOOP;
END $$;

REVOKE ALL ON SCHEMA ab_im FROM PUBLIC;
GRANT USAGE ON SCHEMA ab_platform TO ab_im_app, ab_im_readonly, ab_ops_readonly;
GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA ab_platform TO ab_im_app;
GRANT USAGE ON SCHEMA ab_im TO ab_im_app, ab_im_readonly, ab_ops_readonly;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA ab_im TO ab_im_app;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA ab_im TO ab_im_app;
GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA ab_im TO ab_im_app;
GRANT SELECT ON ALL TABLES IN SCHEMA ab_im TO ab_im_readonly, ab_ops_readonly;
-- Append-only: the send dedup registry is never updated or deleted by the writer.
REVOKE UPDATE, DELETE ON ab_im.im_send_dedup FROM ab_im_app;

DO $$
DECLARE t record;
BEGIN
  FOR t IN
    SELECT c.relname
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
      JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'tenant_id' AND a.attnotnull AND NOT a.attisdropped
     WHERE n.nspname = 'ab_im' AND c.relkind IN ('r', 'p')
  LOOP
    EXECUTE format('ALTER TABLE ab_im.%I ENABLE ROW LEVEL SECURITY', t.relname);
    EXECUTE format('DROP POLICY IF EXISTS p_tenant_isolation ON ab_im.%I', t.relname);
    EXECUTE format($p$CREATE POLICY p_tenant_isolation ON ab_im.%I
                     USING (tenant_id = nullif(current_setting('ab.tenant_id', true), '')::uuid)
                     WITH CHECK (tenant_id = nullif(current_setting('ab.tenant_id', true), '')::uuid)$p$, t.relname);
    EXECUTE format('DROP POLICY IF EXISTS p_worker_all ON ab_im.%I', t.relname);
    EXECUTE format('CREATE POLICY p_worker_all ON ab_im.%I TO ab_im_worker USING (true) WITH CHECK (true)', t.relname);
    EXECUTE format('DROP POLICY IF EXISTS p_ops_read ON ab_im.%I', t.relname);
    EXECUTE format('CREATE POLICY p_ops_read ON ab_im.%I FOR SELECT TO ab_ops_readonly USING (true)', t.relname);
  END LOOP;
END $$;
