-- Reverts 2026-10-27-100013_ab_im_rls (roles are cluster objects shared with other databases and are kept).
DO $$
DECLARE t record;
BEGIN
  FOR t IN SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = 'ab_im' AND c.relkind IN ('r', 'p') AND c.relrowsecurity LOOP
    EXECUTE format('DROP POLICY IF EXISTS p_tenant_isolation ON ab_im.%I', t.relname);
    EXECUTE format('DROP POLICY IF EXISTS p_worker_all ON ab_im.%I', t.relname);
    EXECUTE format('DROP POLICY IF EXISTS p_ops_read ON ab_im.%I', t.relname);
    EXECUTE format('ALTER TABLE ab_im.%I DISABLE ROW LEVEL SECURITY', t.relname);
  END LOOP;
END $$;
REVOKE ALL ON ALL TABLES IN SCHEMA ab_im FROM ab_im_app, ab_im_readonly, ab_ops_readonly;
