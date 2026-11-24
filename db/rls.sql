-- rls.sql — PostgreSQL row-level security (db/schema.md §12, f2 design Decision 3, ADR-0002).
-- Second line of defence: every repository query still carries an explicit tenant predicate (Instrumentation tests).
--
-- Session contract (TenantTx, pooled connections safe): SELECT set_config('ab.tenant_id', '<uuid>', true).
-- Unset / empty => no rows visible and every write rejected (fail closed). GUC name `ab.tenant_id` is a contract.
--
-- Class A: every table and partition with `tenant_id uuid NOT NULL` in mp_*, ab_im and public (except class B):
--   p_tenant_isolation (ALL, PUBLIC)             tenant_id = current tenant
-- Class B: tables isolated through a parent row or with a shared (platform) row set, written out below. The list
--   equals docs/detailed-design/db/rls-exempt.json `parent_policy` plus the five child tables of schema.md §12
--   (asserted by mp-migrations unit test `rls_sql_class_b_matches_rls_exempt_json`):
--   p_tenant_isolation (ALL, PUBLIC)             parent EXISTS / own tenant
--   p_shared_read      (SELECT, PUBLIC)          platform rows readable by every tenant (only where listed)
-- Both classes: p_worker_all (ALL, mp_<d>_worker; public -> mp_platform_worker, ab_im -> ab_im_worker) and
--   p_ops_read (SELECT, mp_ops_readonly).
-- Class C: rls-exempt.json `exempt` tables get no policy. `mp-migrate check` fails on any table in none of A/B/C.
-- No FORCE ROW LEVEL SECURITY: the owner mp_migrator bypasses RLS for backfills; services never connect as owner.
-- Idempotent and stable: a policy is (re)created only when its recorded definition (COMMENT ON POLICY) differs, so a
-- second run writes nothing and `pg_policies` / `\dp` stay byte-identical.

SET client_min_messages = warning;

-- A structured denial lets the application distinguish a missing session GUC from tenant mismatch.
CREATE OR REPLACE FUNCTION mp_platform.reject_unset_rls_tenant(target_schema text)
RETURNS boolean LANGUAGE plpgsql SECURITY INVOKER SET search_path = pg_catalog AS $f$
BEGIN
  RAISE EXCEPTION USING ERRCODE = '42501',
    MESSAGE = 'new row violates row-level security policy: tenant context is unset',
    HINT = 'mp_rls_tenant_unset', DETAIL = target_schema;
END $f$;

-- pg_temp helpers (session-local, never persisted).
CREATE OR REPLACE FUNCTION pg_temp.mp_policy(p_rel regclass, p_name text, p_spec text)
RETURNS void LANGUAGE plpgsql AS $f$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_policy p WHERE p.polrelid = p_rel AND p.polname = p_name
               AND obj_description(p.oid, 'pg_policy') IS NOT DISTINCT FROM p_spec) THEN
    RETURN;
  END IF;
  EXECUTE format('DROP POLICY IF EXISTS %I ON %s', p_name, p_rel);
  EXECUTE format('CREATE POLICY %I ON %s %s', p_name, p_rel, p_spec);
  EXECUTE format('COMMENT ON POLICY %I ON %s IS %L', p_name, p_rel, p_spec);
END $f$;

CREATE OR REPLACE FUNCTION pg_temp.mp_enable_rls(p_rel regclass)
RETURNS void LANGUAGE plpgsql AS $f$
BEGIN
  IF NOT (SELECT relrowsecurity FROM pg_class WHERE oid = p_rel) THEN
    EXECUTE format('ALTER TABLE %s ENABLE ROW LEVEL SECURITY', p_rel);
  END IF;
END $f$;

-- The worker policy permits writes with no GUC regardless of policy evaluation order.
CREATE OR REPLACE FUNCTION pg_temp.mp_write_check(isolation text, target_schema text, worker_role text)
RETURNS text LANGUAGE sql AS $f$
  SELECT format($check$
CASE WHEN nullif(current_setting('ab.tenant_id', true), '') IS NULL
          AND NOT pg_catalog.pg_has_role(current_user, %L, 'USAGE')
     THEN mp_platform.reject_unset_rls_tenant(%L)
     ELSE (%s)
END$check$, worker_role, target_schema, isolation)
$f$;

DO $$
DECLARE
  cur constant text := $c$nullif(current_setting('ab.tenant_id', true), '')::uuid$c$;
  sys constant text := $c$'00000000-0000-0000-0000-000000000000'::uuid$c$;
  t record;
  done text[] := '{}';
  worker text;
  rel regclass;
BEGIN
  -- ---------------------------------------------------------------- class B
  FOR t IN
    SELECT * FROM (VALUES
      ('public', 'tenants',
         format('id = %s', cur), format('%s = %s', cur, sys)),
      ('mp_identity', 'host_app_key',
         format('EXISTS (SELECT 1 FROM mp_identity.host_app p WHERE p.id = host_app_id AND p.tenant_id = %s)', cur), NULL),
      ('mp_identity', 'host_app_admin',
         format('EXISTS (SELECT 1 FROM mp_identity.host_app p WHERE p.id = host_app_id AND p.tenant_id = %s)', cur), NULL),
      ('mp_identity', 'push_credential',
         format('EXISTS (SELECT 1 FROM mp_identity.host_app p WHERE p.id = host_app_id AND p.tenant_id = %s)', cur), NULL),
      ('mp_developer', 'developer_member',
         format('EXISTS (SELECT 1 FROM mp_developer.developer_org p WHERE p.id = org_id AND p.tenant_id = %s)', cur), NULL),
      ('mp_developer', 'member_invite',
         format('EXISTS (SELECT 1 FROM mp_developer.developer_org p WHERE p.id = org_id AND p.tenant_id = %s)', cur), NULL),
      ('mp_miniapp', 'miniapp_i18n',
         format('EXISTS (SELECT 1 FROM mp_miniapp.miniapp p WHERE p.id = miniapp_id AND p.tenant_id = %s)', cur), NULL),
      ('mp_miniapp', 'scan_report',
         format('EXISTS (SELECT 1 FROM mp_miniapp.miniapp_version p WHERE p.id = version_id AND p.tenant_id = %s)', cur), NULL),
      ('mp_review', 'review_template',
         format('tenant_id = %s', cur), 'tenant_id IS NULL'),
      ('mp_auth', 'openid_mapping',
         format('EXISTS (SELECT 1 FROM mp_auth.mp_user p WHERE p.id = user_id AND p.tenant_id = %s)', cur), NULL),
      ('mp_auth', 'unionid_mapping',
         format('EXISTS (SELECT 1 FROM mp_auth.mp_user p WHERE p.id = user_id AND p.tenant_id = %s)', cur), NULL),
      ('mp_auth', 'refresh_token',
         format('EXISTS (SELECT 1 FROM mp_auth.refresh_family p WHERE p.id = family_id AND p.tenant_id = %s)', cur), NULL),
      ('mp_notify', 'mail_template',
         format('tenant_id = %s', cur), format('tenant_id = %s', sys))
    ) AS v(nsp, rel, isolation, shared_read)
  LOOP
    done := done || format('%s.%s', t.nsp, t.rel);
    CONTINUE WHEN to_regclass(format('%I.%I', t.nsp, t.rel)) IS NULL;
    worker := CASE WHEN t.nsp = 'public' THEN 'mp_platform_worker' ELSE t.nsp || '_worker' END;
    rel := format('%I.%I', t.nsp, t.rel)::regclass;
    PERFORM pg_temp.mp_enable_rls(rel);
    PERFORM pg_temp.mp_policy(rel, 'p_tenant_isolation',
      format('USING (%s) WITH CHECK (%s)', t.isolation, pg_temp.mp_write_check(t.isolation, t.nsp, worker)));
    IF t.shared_read IS NOT NULL THEN
      PERFORM pg_temp.mp_policy(rel, 'p_shared_read', format('FOR SELECT USING (%s)', t.shared_read));
    ELSE
      EXECUTE format('DROP POLICY IF EXISTS p_shared_read ON %s', rel);
    END IF;
    PERFORM pg_temp.mp_policy(rel, 'p_worker_all', format('TO %I USING (true) WITH CHECK (true)', worker));
    PERFORM pg_temp.mp_policy(rel, 'p_ops_read', 'FOR SELECT TO mp_ops_readonly USING (true)');
  END LOOP;

  -- ---------------------------------------------------------------- class A
  FOR t IN
    SELECT n.nspname AS nsp, c.relname AS rel
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
      JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'tenant_id' AND a.attnotnull AND NOT a.attisdropped
                         AND a.atttypid = 'uuid'::regtype
     WHERE (n.nspname LIKE 'mp\_%' OR n.nspname IN ('ab_im', 'public'))
       AND c.relkind IN ('r', 'p')
     ORDER BY 1, 2
  LOOP
    CONTINUE WHEN format('%s.%s', t.nsp, t.rel) = ANY (done);
    worker := CASE t.nsp WHEN 'public' THEN 'mp_platform_worker' WHEN 'ab_im' THEN 'ab_im_worker' ELSE t.nsp || '_worker' END;
    rel := format('%I.%I', t.nsp, t.rel)::regclass;
    PERFORM pg_temp.mp_enable_rls(rel);
    PERFORM pg_temp.mp_policy(rel, 'p_tenant_isolation',
      format('USING (tenant_id = %s) WITH CHECK (%s)', cur, pg_temp.mp_write_check(format('tenant_id = %s', cur), t.nsp, worker)));
    PERFORM pg_temp.mp_policy(rel, 'p_worker_all', format('TO %I USING (true) WITH CHECK (true)', worker));
    PERFORM pg_temp.mp_policy(rel, 'p_ops_read', 'FOR SELECT TO mp_ops_readonly USING (true)');
  END LOOP;
END $$;

RESET client_min_messages;
