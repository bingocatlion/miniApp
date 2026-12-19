-- roles.sql — database roles and the GRANT matrix (db/schema.md header and §12, services/mp-server.md §7).
-- Order: mp-migrate up -> roles.sql -> rls.sql (ops/cicd-and-migrations.md §6). Idempotent: every statement either
-- checks first or is a GRANT/REVOKE that converges, so running it twice leaves `\dp` unchanged.
--
-- Role model (all NOLOGIN; login users are granted membership by IaC / the local bootstrap, never created here):
--   mp_migrator          owns every schema and table (runs migrations, bypasses RLS: no FORCE). Never used by services.
--   mp_<d>_app           single writer of schema mp_<d>: DML on its own schema; INSERT on the shared outbox tables.
--   mp_<d>_readonly      SELECT on its own schema.
--   mp_<d>_worker        background jobs; member of mp_<d>_app; RLS policy p_worker_all (all tenants).
--   mp_ops_readonly      operator cross-tenant SELECT on every mp_ schema and the kept public tables (p_ops_read).
-- Kept backend tables in public (0001): SELECT for every app / readonly role; writers: tenants -> mp_saas_app,
-- files -> mp_file_app, users / routers / casbin_rule / auth_refresh_sessions / auth_session_outbox -> mp_identity_app.
-- Roles, membership and grants are cluster-wide or per database; each CREATE ROLE / GRANT role runs only when missing.

DO $$
DECLARE
  d text;
  r text;
  domains text[] := ARRAY['platform', 'saas', 'identity', 'developer', 'miniapp', 'review', 'release', 'dist',
                          'auth', 'search', 'analytics', 'audit', 'notify', 'file'];
  kept constant text[] := ARRAY['tenants', 'users', 'routers', 'casbin_rule', 'files', 'auth_refresh_sessions', 'auth_session_outbox'];
  kept_writer constant text[] := ARRAY['mp_saas_app', 'mp_identity_app', 'mp_identity_app', 'mp_identity_app', 'mp_file_app',
                                       'mp_identity_app', 'mp_identity_app'];
  i int;
BEGIN
  IF to_regnamespace('mp_im') IS NOT NULL THEN
    domains := array_append(domains, 'im');
  END IF;

  FOREACH r IN ARRAY ARRAY['mp_migrator', 'mp_ops_readonly'] LOOP
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = r) THEN
      BEGIN
        EXECUTE format('CREATE ROLE %I NOLOGIN', r);
      EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL;
      END;
    END IF;
  END LOOP;
  EXECUTE 'GRANT USAGE ON SCHEMA mp_platform TO mp_ops_readonly';

  FOREACH d IN ARRAY domains LOOP
    FOREACH r IN ARRAY ARRAY['mp_' || d || '_app', 'mp_' || d || '_readonly', 'mp_' || d || '_worker'] LOOP
      IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = r) THEN
        BEGIN
          EXECUTE format('CREATE ROLE %I NOLOGIN', r);
        EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL;
        END;
      END IF;
    END LOOP;
    IF NOT pg_has_role('mp_' || d || '_worker', 'mp_' || d || '_app', 'MEMBER') THEN
      EXECUTE format('GRANT %I TO %I', 'mp_' || d || '_app', 'mp_' || d || '_worker');
    END IF;

    EXECUTE format('REVOKE ALL ON SCHEMA %I FROM PUBLIC', 'mp_' || d);
    -- shared helpers (uuid_v7, DOMAINs, partition helpers)
    EXECUTE format('GRANT USAGE ON SCHEMA mp_platform TO %I, %I', 'mp_' || d || '_app', 'mp_' || d || '_readonly');
    EXECUTE format('GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA mp_platform TO %I', 'mp_' || d || '_app');
    -- writer
    EXECUTE format('GRANT USAGE ON SCHEMA %I TO %I', 'mp_' || d, 'mp_' || d || '_app');
    EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA %I TO %I', 'mp_' || d, 'mp_' || d || '_app');
    EXECUTE format('GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA %I TO %I', 'mp_' || d, 'mp_' || d || '_app');
    EXECUTE format('GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA %I TO %I', 'mp_' || d, 'mp_' || d || '_app');
    -- readers
    EXECUTE format('GRANT USAGE ON SCHEMA %I TO %I, mp_ops_readonly', 'mp_' || d, 'mp_' || d || '_readonly');
    EXECUTE format('GRANT SELECT ON ALL TABLES IN SCHEMA %I TO %I, mp_ops_readonly', 'mp_' || d, 'mp_' || d || '_readonly');
    -- Runtime audit partitions take their access rules from the partitioned parent.
    -- Other audit tables receive their explicit grants above each time migrations run.
    IF d = 'audit' THEN
      ALTER DEFAULT PRIVILEGES IN SCHEMA mp_audit REVOKE ALL ON TABLES FROM mp_audit_app, mp_audit_readonly, mp_ops_readonly;
    ELSE
      EXECUTE format('ALTER DEFAULT PRIVILEGES IN SCHEMA %I GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO %I', 'mp_' || d, 'mp_' || d || '_app');
      EXECUTE format('ALTER DEFAULT PRIVILEGES IN SCHEMA %I GRANT SELECT ON TABLES TO %I, mp_ops_readonly', 'mp_' || d, 'mp_' || d || '_readonly');
    END IF;
    EXECUTE format('ALTER DEFAULT PRIVILEGES IN SCHEMA %I GRANT USAGE, SELECT ON SEQUENCES TO %I', 'mp_' || d, 'mp_' || d || '_app');

    -- kept public tables: every domain reads them
    FOREACH r IN ARRAY kept LOOP
      EXECUTE format('GRANT SELECT ON public.%I TO %I, %I', r, 'mp_' || d || '_app', 'mp_' || d || '_readonly');
    END LOOP;

    -- shared outbox / infrastructure tables written inside the handler's single TenantTx (mp-server.md §7, design
    -- Decision 7 and 9): idempotency record, search / analytics outbox, audit, webhook, inbox and mail queues.
    EXECUTE format('GRANT USAGE ON SCHEMA mp_search, mp_analytics, mp_audit, mp_notify TO %I', 'mp_' || d || '_app');
    EXECUTE format('GRANT SELECT, INSERT ON mp_platform.idempotency_key TO %I', 'mp_' || d || '_app');
    EXECUTE format('GRANT INSERT ON mp_search.search_outbox, mp_analytics.analytics_outbox, mp_audit.audit_log, '
                   'mp_notify.webhook_delivery, mp_notify.inbox_item, mp_notify.mail_queue TO %I', 'mp_' || d || '_app');
    EXECUTE format('GRANT USAGE ON SEQUENCE mp_search.search_outbox_id_seq, mp_search.generation_seq, '
                   'mp_analytics.analytics_outbox_id_seq, mp_audit.audit_log_id_seq, mp_notify.webhook_delivery_id_seq, '
                   'mp_notify.inbox_item_id_seq, mp_notify.mail_queue_id_seq TO %I', 'mp_' || d || '_app');
    EXECUTE format('GRANT EXECUTE ON FUNCTION mp_audit.enqueue_mirror(uuid, bigint, timestamptz, text) TO %I', 'mp_' || d || '_app');
  END LOOP;

  -- kept public tables: single writers and operator reads
  FOR i IN 1 .. array_length(kept, 1) LOOP
    EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON public.%I TO %I', kept[i], kept_writer[i]);
    EXECUTE format('GRANT SELECT ON public.%I TO mp_ops_readonly', kept[i]);
  END LOOP;
  GRANT USAGE, SELECT ON SEQUENCE public.routers_id_seq, public.casbin_rule_id_seq TO mp_identity_app;

  -- Audit access through the parent enforces both append-only writes and tenant RLS.
  REVOKE UPDATE, DELETE ON mp_audit.audit_log FROM mp_audit_app;
  FOR r IN SELECT relid::text FROM pg_partition_tree('mp_audit.audit_log') WHERE level > 0
  LOOP
    EXECUTE format('REVOKE ALL ON TABLE %s FROM mp_audit_app, mp_audit_readonly, mp_ops_readonly', r);
  END LOOP;

  -- Release events are append-only on the parent and every partition.
  FOR r IN
    SELECT format('%I.%I', n.nspname, c.relname)
      FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE c.relkind IN ('r', 'p')
       AND n.nspname = 'mp_release' AND (c.relname = 'release_event' OR c.relname LIKE 'release\_event\_p%')
     ORDER BY 1
  LOOP
    EXECUTE format('REVOKE UPDATE, DELETE ON %s FROM mp_release_app', r);
  END LOOP;

  -- The startup assertion (mp_migrations::assert_no_pending) and `mp-migrate check` run as non-owner service roles.
  IF to_regclass('public.__diesel_schema_migrations') IS NOT NULL THEN
    GRANT SELECT ON public.__diesel_schema_migrations TO PUBLIC;
  END IF;
END $$;

-- Partition DDL and cross-domain retention checks are exposed only through narrow SECURITY DEFINER routines.
REVOKE EXECUTE ON FUNCTION mp_platform.ensure_managed_partition(regclass, date, text),
  mp_platform.audit_retention_days(),
  mp_platform.analytics_partition_is_expired(regclass, timestamptz),
  mp_platform.record_audit_partition_archive(regclass, text),
  mp_platform.read_audit_partition_page(regclass, bigint, integer),
  mp_platform.read_audit_partition_page(regclass, bigint, timestamptz, integer),
  mp_platform.complete_audit_partition_archive(regclass, text, bigint),
  mp_platform.drop_managed_partition(regclass, regclass)
 FROM PUBLIC, mp_platform_app, mp_saas_app, mp_identity_app, mp_developer_app, mp_miniapp_app, mp_review_app, mp_release_app,
  mp_dist_app, mp_auth_app, mp_search_app, mp_analytics_app, mp_audit_app, mp_notify_app, mp_file_app;
REVOKE EXECUTE ON FUNCTION mp_platform.record_audit_partition_archive(regclass, text)
FROM mp_platform_worker;
GRANT EXECUTE ON FUNCTION mp_platform.ensure_managed_partition(regclass, date, text),
  mp_platform.audit_retention_days(),
  mp_platform.analytics_partition_is_expired(regclass, timestamptz),
  mp_platform.read_audit_partition_page(regclass, bigint, integer),
  mp_platform.read_audit_partition_page(regclass, bigint, timestamptz, integer),
  mp_platform.complete_audit_partition_archive(regclass, text, bigint),
  mp_platform.drop_managed_partition(regclass, regclass)
TO mp_platform_worker;
-- Name resolution for the allow-listed SECURITY DEFINER partition routines; no table DML is granted here.
GRANT USAGE ON SCHEMA mp_auth, mp_audit, mp_analytics, mp_notify, mp_release TO mp_platform_worker;
-- The platform TTL worker owns bounded cleanup of expired idempotency records.
GRANT DELETE ON mp_platform.idempotency_key TO mp_platform_worker;

-- The core authorization-session dispatcher uses the narrow cross-tenant lease routine.
DO $$ BEGIN
  IF to_regprocedure('mp_identity.claim_auth_session_outbox(text,bigint,bigint,bigint)') IS NOT NULL THEN
    REVOKE EXECUTE ON FUNCTION mp_identity.claim_auth_session_outbox(text, bigint, bigint, bigint)
      FROM PUBLIC, mp_identity_app, mp_identity_worker;
    GRANT USAGE ON SCHEMA mp_identity TO mp_platform_worker;
    GRANT EXECUTE ON FUNCTION mp_identity.claim_auth_session_outbox(text, bigint, bigint, bigint)
      TO mp_platform_worker;
  END IF;
END $$;

-- Policy revision advances only in the owner-run trigger.
DO $$ BEGIN
  IF to_regclass('mp_identity.casbin_policy_revision') IS NOT NULL THEN
    REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON mp_identity.casbin_policy_revision
      FROM mp_identity_app, mp_identity_worker;
    REVOKE EXECUTE ON FUNCTION mp_identity.advance_casbin_policy_revision()
      FROM PUBLIC, mp_identity_app, mp_identity_worker;
  END IF;
END $$;

-- Analytics workers may read only the retention limit of a tenant's plan.
REVOKE EXECUTE ON FUNCTION mp_analytics.retention_plans(uuid[]) FROM PUBLIC, mp_analytics_app;
GRANT EXECUTE ON FUNCTION mp_analytics.retention_plans(uuid[]) TO mp_analytics_worker;

-- Search workers read scoped projection columns without cross-domain table grants.
REVOKE EXECUTE ON FUNCTION mp_search.projection_keys(uuid[], uuid[]),
  mp_search.read_miniapps(uuid[], uuid[]),
  mp_search.read_versions(uuid[], uuid[]), mp_search.read_orgs(uuid[], uuid[]),
  mp_search.scan_rebuild_keys(uuid, text, uuid, integer)
FROM PUBLIC, mp_search_app, mp_search_readonly;
GRANT EXECUTE ON FUNCTION mp_search.read_miniapps(uuid[], uuid[]),
  mp_search.read_versions(uuid[], uuid[]), mp_search.read_orgs(uuid[], uuid[]),
  mp_search.scan_rebuild_keys(uuid, text, uuid, integer)
TO mp_search_worker;
DO $$ BEGIN
  IF to_regprocedure('mp_search.read_versions_with_scope(uuid[],uuid[])') IS NOT NULL THEN
    REVOKE EXECUTE ON FUNCTION mp_search.read_versions_with_scope(uuid[], uuid[])
      FROM PUBLIC, mp_search_app, mp_search_readonly;
    GRANT EXECUTE ON FUNCTION mp_search.read_versions_with_scope(uuid[], uuid[]) TO mp_search_worker;
  END IF;
END $$;

-- Distribution snapshots join only the columns used by manifest and launch decisions.
-- These column grants leave the joined rows subject to RLS and preserve ownership of writes.
GRANT USAGE ON SCHEMA mp_miniapp, mp_release, mp_identity, mp_auth, mp_saas TO mp_dist_app;
GRANT SELECT (id, tenant_id, app_id, app_alias, state, listing, name, category, icon_file_id,
              capabilities, approved_scopes)
  ON mp_miniapp.miniapp TO mp_dist_app;
GRANT SELECT (miniapp_id, locale, name) ON mp_miniapp.miniapp_i18n TO mp_dist_app;
GRANT SELECT (id, tenant_id, miniapp_id, package_id, version_name)
  ON mp_miniapp.miniapp_version TO mp_dist_app;
GRANT SELECT (id, tenant_id, miniapp_id, storage_key, sha256, size_bytes, app_config, pages)
  ON mp_miniapp.package_artifact TO mp_dist_app;
GRANT SELECT (tenant_id, miniapp_id, version_id, version_code, slot, ratio, state)
  ON mp_release.release TO mp_dist_app;
GRANT SELECT (tenant_id, miniapp_id, host_app_id, state)
  ON mp_release.miniapp_host_binding TO mp_dist_app;
GRANT SELECT (id, tenant_id, state) ON mp_identity.host_app TO mp_dist_app;
GRANT SELECT (id, is_default, search_tier) ON mp_saas.tenant_plan TO mp_dist_app;
GRANT SELECT (tenant_id, miniapp_id, environment, allowed_domains) ON mp_auth.oauth_client TO mp_dist_app;
-- Host-signed SDK events can be the tenant's first device activity.
GRANT EXECUTE ON FUNCTION mp_auth.initialize_tenant_key(uuid, bytea) TO mp_dist_app;
DO $$
BEGIN
  IF to_regprocedure('mp_dist.read_launch_device_hash(uuid,uuid,uuid)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_dist.read_launch_device_hash(uuid, uuid, uuid) TO mp_dist_app;
  END IF;
  IF to_regprocedure('mp_dist.lock_launch_device(uuid,uuid,uuid)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_dist.lock_launch_device(uuid, uuid, uuid) TO mp_dist_app;
  END IF;
END $$;

-- Identity registration reads only the plan fields required to enforce its host allowance.
GRANT USAGE ON SCHEMA mp_saas TO mp_identity_app;
GRANT SELECT (id, is_default, max_host_apps) ON mp_saas.tenant_plan TO mp_identity_app;
-- The console reads display-only locale overrides under the authenticated tenant transaction.
GRANT SELECT (tenant_id, locale, key, value) ON mp_saas.tenant_i18n_override TO mp_identity_app;

-- Device registration verifies an active host in the caller's tenant scope.
GRANT USAGE ON SCHEMA mp_identity TO mp_auth_app;
GRANT SELECT (id, tenant_id, state, user_source) ON mp_identity.host_app TO mp_auth_app;
GRANT USAGE ON SCHEMA mp_dist TO mp_auth_app;
GRANT SELECT (id, tenant_id, host_app_id, user_id, expires_at) ON mp_dist.host_session TO mp_auth_app;
GRANT EXECUTE ON FUNCTION mp_dist.issue_manifest_token(uuid, uuid, uuid, bytea, timestamptz)
  TO mp_auth_app;
DO $$
BEGIN
  IF to_regprocedure('mp_dist.issue_manifest_token(uuid,uuid,uuid,bytea,timestamptz,integer)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_dist.issue_manifest_token(uuid, uuid, uuid, bytea, timestamptz, integer)
      TO mp_auth_app;
  END IF;
END $$;
-- Authentication also verifies host-signed device challenges through these scoped functions.
GRANT EXECUTE ON FUNCTION mp_dist.lookup_host_signing_key(text, timestamptz),
  mp_dist.mark_host_signing_key_used(uuid, uuid, uuid, timestamptz) TO mp_auth_app;
GRANT USAGE ON SCHEMA mp_saas TO mp_auth_app;
GRANT SELECT (tenant_id, kind, domain, state) ON mp_saas.tenant_domain TO mp_auth_app;
GRANT SELECT (id, is_default, auth_tier, max_devices_per_user) ON mp_saas.tenant_plan TO mp_auth_app;

-- Public key discovery can identify one exact issuer without a tenant GUC.
DO $$
BEGIN
  IF to_regprocedure('mp_auth.resolve_oauth_issuer(text,text)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_auth.resolve_oauth_issuer(text,text) TO mp_auth_app;
  END IF;
END $$;

-- The auth readonly role can resolve a certificate status within its tenant.
DO $$
BEGIN
  IF to_regprocedure('mp_auth.read_device_certificate_status(uuid,uuid,uuid,uuid,bytea,timestamptz,timestamptz)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_auth.read_device_certificate_status(
      uuid, uuid, uuid, uuid, bytea, timestamptz, timestamptz) TO mp_auth_readonly;
  END IF;
END $$;

-- The async auth worker may revoke manifests only for an existing pending host job.
DO $$
BEGIN
  IF to_regprocedure('mp_dist.revoke_host_manifest_for_job(bigint,timestamptz)') IS NOT NULL THEN
    REVOKE EXECUTE ON FUNCTION mp_dist.revoke_host_manifest_for_job(bigint,timestamptz) FROM mp_dist_app;
    GRANT EXECUTE ON FUNCTION mp_dist.revoke_host_manifest_for_job(bigint,timestamptz) TO mp_auth_worker;
  END IF;
  IF to_regprocedure('mp_dist.revoke_host_manifest_cache_keys_for_job(bigint,timestamptz)') IS NOT NULL THEN
    REVOKE EXECUTE ON FUNCTION mp_dist.revoke_host_manifest_cache_keys_for_job(bigint,timestamptz) FROM mp_dist_app;
    GRANT EXECUTE ON FUNCTION mp_dist.revoke_host_manifest_cache_keys_for_job(bigint,timestamptz) TO mp_auth_worker;
  END IF;
END $$;

-- Pairwise subject mappings verify that each target belongs to the authenticated tenant.
GRANT USAGE ON SCHEMA mp_miniapp, mp_developer TO mp_auth_app;
GRANT SELECT (id, tenant_id) ON mp_miniapp.miniapp, mp_developer.developer_org TO mp_auth_app;
GRANT SELECT (org_id) ON mp_miniapp.miniapp TO mp_auth_app;

-- Metadata changes authorize the caller against the owning organization under tenant RLS.
GRANT USAGE ON SCHEMA mp_developer TO mp_miniapp_app;
GRANT SELECT (id, tenant_id, state) ON mp_developer.developer_org TO mp_miniapp_app;
GRANT SELECT (org_id, user_id, role, state) ON mp_developer.developer_member TO mp_miniapp_app;

-- Review decisions resolve subscription and plan metadata within the workflow tenant.
GRANT USAGE ON SCHEMA mp_auth, mp_saas TO mp_review_app;
GRANT SELECT (tenant_id, miniapp_id, client_id, webhook_url, webhook_events, webhook_disabled_at)
  ON mp_auth.oauth_client TO mp_review_app;
GRANT SELECT (id, is_default, review_mode, platform_sample_ratio) ON mp_saas.tenant_plan TO mp_review_app;
GRANT SELECT (tenant_id, review_mode_override) ON mp_saas.tenant_settings TO mp_review_app;

-- Publication reads membership, version and package data and writes only lifecycle columns.
GRANT USAGE ON SCHEMA mp_miniapp, mp_developer, mp_auth TO mp_release_app;
GRANT SELECT (id, tenant_id, org_id, app_id, app_alias, state, listing, revision, capabilities,
              approved_scopes, min_dimina_version) ON mp_miniapp.miniapp TO mp_release_app;
GRANT UPDATE (listing, listing_reason, revision) ON mp_miniapp.miniapp TO mp_release_app;
GRANT SELECT (id, tenant_id, miniapp_id, version_name, state, declared_capabilities, declared_scopes,
              package_id, revision) ON mp_miniapp.miniapp_version TO mp_release_app;
GRANT UPDATE (state, revision) ON mp_miniapp.miniapp_version TO mp_release_app;
GRANT SELECT (id, tenant_id, miniapp_id, storage_key, sha256, size_bytes)
  ON mp_miniapp.package_artifact TO mp_release_app;
GRANT SELECT (id, tenant_id, state) ON mp_developer.developer_org TO mp_release_app;
GRANT SELECT (org_id, user_id, role, state) ON mp_developer.developer_member TO mp_release_app;
GRANT SELECT (tenant_id, miniapp_id, client_id, webhook_url, webhook_events, webhook_disabled_at)
  ON mp_auth.oauth_client TO mp_release_app;
DO $$
BEGIN
  IF to_regprocedure('mp_release.storage_quota_allows(uuid)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_release.storage_quota_allows(uuid) TO mp_release_app;
  END IF;
END $$;

-- SDK authorization evaluates only the current app, host binding and scope policy.
GRANT USAGE ON SCHEMA mp_release TO mp_auth_app;
GRANT SELECT (app_id, state, listing, approved_scopes, name) ON mp_miniapp.miniapp TO mp_auth_app;
GRANT SELECT (tenant_id, miniapp_id, host_app_id, state)
  ON mp_release.miniapp_host_binding TO mp_auth_app;
GRANT SELECT (tenant_id, auth_policy) ON mp_saas.tenant_settings TO mp_auth_app;

-- Auth can atomically queue native OTP notifications. Notify owns delivery and retention.
DO $$
BEGIN
  IF to_regclass('mp_notify.native_otp_delivery') IS NOT NULL THEN
    GRANT INSERT ON mp_notify.native_otp_delivery TO mp_auth_app;
  END IF;
END $$;

-- IM set (feature `im`, db/migrations/im 0100_ab_im_baseline, ADR-0007): only when schema ab_im exists. Roles follow the
-- upstream ab_im_rls template: ab_im_app single writer (DML), ab_im_worker cross-tenant jobs (member of ab_im_app,
-- RLS p_worker_all), ab_im_readonly reader; operators read through mp_ops_readonly (p_ops_read). IM code resolves its
-- tables unqualified, so the writer roles default to search_path ab_im, public.
DO $$
DECLARE
  r text;
BEGIN
  IF to_regnamespace('ab_im') IS NULL THEN
    RETURN;
  END IF;
  FOREACH r IN ARRAY ARRAY['ab_im_app', 'ab_im_worker', 'ab_im_readonly'] LOOP
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = r) THEN
      BEGIN
        EXECUTE format('CREATE ROLE %I NOLOGIN', r);
      EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL;
      END;
    END IF;
  END LOOP;
  IF NOT pg_has_role('ab_im_worker', 'ab_im_app', 'MEMBER') THEN
    GRANT ab_im_app TO ab_im_worker;
  END IF;
  FOREACH r IN ARRAY ARRAY['ab_im_app', 'ab_im_worker'] LOOP
    IF NOT EXISTS (SELECT 1 FROM pg_db_role_setting s JOIN pg_roles ro ON ro.oid = s.setrole
                    WHERE s.setdatabase = 0 AND ro.rolname = r AND 'search_path=ab_im, public' = ANY (s.setconfig)) THEN
      BEGIN
        EXECUTE format('ALTER ROLE %I SET search_path = ab_im, public', r);
      EXCEPTION WHEN insufficient_privilege OR unique_violation OR internal_error THEN NULL;
      END;
    END IF;
  END LOOP;

  REVOKE ALL ON SCHEMA ab_im FROM PUBLIC;
  GRANT USAGE ON SCHEMA mp_platform TO ab_im_app, ab_im_readonly;
  GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA mp_platform TO ab_im_app;
  GRANT USAGE ON SCHEMA ab_im TO ab_im_app, ab_im_readonly, mp_ops_readonly;
  GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA ab_im TO ab_im_app;
  GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA ab_im TO ab_im_app;
  GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA ab_im TO ab_im_app;
  GRANT SELECT ON ALL TABLES IN SCHEMA ab_im TO ab_im_readonly, mp_ops_readonly;
  -- Append-only: the send dedup registry is never updated or deleted by the writer.
  REVOKE UPDATE, DELETE ON ab_im.im_send_dedup FROM ab_im_app;
  IF to_regclass('ab_im.wire2_resume_sessions') IS NOT NULL THEN
    -- Session payloads are readable only through the exact one-time claim.
    REVOKE SELECT, UPDATE, DELETE ON ab_im.wire2_resume_sessions FROM ab_im_app;
    REVOKE SELECT ON ab_im.wire2_resume_sessions FROM ab_im_readonly, mp_ops_readonly;
  END IF;
  IF to_regprocedure('mp_im.peer_certificate_binding(uuid,bigint,bigint,bigint)') IS NOT NULL THEN
    GRANT USAGE ON SCHEMA mp_im, mp_auth TO ab_im_app;
    GRANT EXECUTE ON FUNCTION mp_im.peer_certificate_binding(uuid,bigint,bigint,bigint),
      mp_auth.device_certificate_public_keys(timestamptz,text),
      mp_auth.read_device_certificate_status(uuid,uuid,uuid,uuid,bytea,timestamptz,timestamptz)
      TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.peer_scope_is_enabled(uuid,bigint)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_im.peer_scope_is_enabled(uuid,bigint) TO ab_im_app;
  END IF;
  IF to_regclass('ab_im.p2p_call_device_keys') IS NOT NULL THEN
    REVOKE SELECT, INSERT, UPDATE, DELETE ON ab_im.p2p_call_device_keys FROM ab_im_app, ab_im_readonly, mp_ops_readonly;
    GRANT EXECUTE ON FUNCTION
      mp_im.publish_call_device_key(uuid,bigint,bigint,bigint,uuid,bigint,bigint,bytea,bytea,text,timestamptz),
      mp_im.read_call_device_key(uuid,bigint,bigint,bigint,bigint,timestamptz)
      TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.read_own_call_key_revision(uuid,bigint,bigint,bigint)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_im.read_own_call_key_revision(uuid,bigint,bigint,bigint) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.authorize_mailbox_sender(uuid,bigint,bigint,bigint)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_im.authorize_mailbox_sender(uuid,bigint,bigint,bigint) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.plain_dm_allowed(uuid,bigint,bigint,bigint)') IS NOT NULL THEN
    GRANT USAGE ON SCHEMA mp_im TO ab_im_app;
    GRANT EXECUTE ON FUNCTION mp_im.plain_dm_allowed(uuid,bigint,bigint,bigint) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.read_device_push_owners(uuid,bigint,bigint,bigint,bigint,uuid)') IS NOT NULL THEN
    GRANT USAGE ON SCHEMA mp_im TO ab_im_app;
    GRANT EXECUTE ON FUNCTION mp_im.read_device_push_owners(uuid,bigint,bigint,bigint,bigint,uuid) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.allocate_protocol_user(uuid,uuid)') IS NOT NULL THEN
    REVOKE EXECUTE ON FUNCTION mp_im.allocate_protocol_user(uuid,uuid) FROM mp_im_app;
    GRANT USAGE ON SCHEMA mp_im TO mp_auth_app;
    GRANT EXECUTE ON FUNCTION mp_im.allocate_protocol_user(uuid,uuid) TO mp_auth_app;
  END IF;
  IF to_regprocedure('mp_im.prepare_device_credentials(uuid,bytea,uuid,mp_platform.environment,bigint,timestamptz)') IS NOT NULL THEN
    REVOKE EXECUTE ON FUNCTION mp_im.prepare_device_credentials(uuid,bytea,uuid,mp_platform.environment,bigint,timestamptz) FROM mp_im_app;
    GRANT USAGE ON SCHEMA mp_im TO mp_auth_app;
    GRANT EXECUTE ON FUNCTION mp_im.prepare_device_credentials(uuid,bytea,uuid,mp_platform.environment,bigint,timestamptz) TO mp_auth_app;
  END IF;
  IF to_regprocedure('mp_im.read_platform_wire2_device_session(uuid,uuid,bigint,bigint,bigint,timestamptz)') IS NOT NULL THEN
    GRANT USAGE ON SCHEMA mp_im TO ab_im_app;
    GRANT EXECUTE ON FUNCTION mp_im.read_platform_wire2_device_session(uuid,uuid,bigint,bigint,bigint,timestamptz) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.is_device_credential_tenant_suspended(bytea,timestamptz)') IS NOT NULL THEN
    GRANT USAGE ON SCHEMA mp_im TO mp_auth_app;
    GRANT EXECUTE ON FUNCTION mp_im.is_device_credential_tenant_suspended(bytea,timestamptz) TO mp_auth_app;
  END IF;
  IF to_regprocedure('mp_im.prepare_user_credentials(uuid,bytea,bytea,uuid,mp_platform.environment,bigint,timestamptz)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_im.prepare_user_credentials(uuid,bytea,bytea,uuid,mp_platform.environment,bigint,timestamptz) TO mp_auth_app;
    GRANT EXECUTE ON FUNCTION mp_im.read_platform_wire2_user_session(uuid,uuid,uuid,bigint,bigint,bigint,timestamptz) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.can_rotate_wire2_user_session(uuid,bigint,bigint,bigint,uuid,uuid,uuid,uuid,timestamptz)') IS NOT NULL THEN
    REVOKE EXECUTE ON FUNCTION mp_im.can_rotate_wire2_user_session(
      uuid,bigint,bigint,bigint,uuid,uuid,uuid,uuid,timestamptz) FROM mp_im_app;
    GRANT EXECUTE ON FUNCTION mp_im.can_rotate_wire2_user_session(
      uuid,bigint,bigint,bigint,uuid,uuid,uuid,uuid,timestamptz) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.has_active_platform_push_owner(uuid,bigint,bigint,bigint,timestamptz)') IS NOT NULL THEN
    GRANT USAGE ON SCHEMA mp_im TO ab_im_app;
    GRANT EXECUTE ON FUNCTION mp_im.has_active_platform_push_owner(uuid,bigint,bigint,bigint,timestamptz) TO ab_im_app;
  END IF;
  IF to_regclass('ab_im.web_push_subscriptions') IS NOT NULL THEN
    REVOKE SELECT ON ab_im.web_push_subscriptions FROM ab_im_readonly, mp_ops_readonly;
    GRANT EXECUTE ON FUNCTION ab_im.bind_web_push_subscription(uuid,bigint,bigint,bigint,uuid,uuid,uuid,bytea),
      ab_im.retire_web_push_subscription(uuid,bigint,bigint,bigint,uuid),
      ab_im.active_web_push_subscriptions(uuid,bigint,bigint) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.read_web_push_browser(uuid,bigint,bytea)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_im.read_web_push_browser(uuid,bigint,bytea) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.can_transfer_web_push_session(uuid,bigint,bigint,bigint,uuid,uuid,timestamptz)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_im.can_transfer_web_push_session(uuid,bigint,bigint,bigint,uuid,uuid,timestamptz) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.read_protocol_user_profile(uuid,bigint,bigint)') IS NOT NULL THEN
    GRANT USAGE ON SCHEMA mp_im TO ab_im_app;
    GRANT EXECUTE ON FUNCTION mp_im.read_protocol_user_profile(uuid,bigint,bigint) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.search_protocol_users(uuid,bigint,text,integer)') IS NOT NULL THEN
    GRANT USAGE ON SCHEMA mp_im TO ab_im_app;
    GRANT EXECUTE ON FUNCTION mp_im.search_protocol_users(uuid,bigint,text,integer),
      mp_im.read_protocol_user_identity(uuid,bigint,bigint) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.read_host_push_credential(uuid,bigint,text)') IS NOT NULL THEN
    GRANT USAGE ON SCHEMA mp_im TO ab_im_app;
    GRANT EXECUTE ON FUNCTION mp_im.read_host_push_credential(uuid,bigint,text) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.enqueue_host_push_credential_alert(uuid,bigint,uuid,text,bigint)') IS NOT NULL THEN
    REVOKE EXECUTE ON FUNCTION mp_im.enqueue_host_push_credential_alert(uuid,bigint,uuid,text,bigint) FROM mp_im_app;
    GRANT USAGE ON SCHEMA mp_im TO ab_im_app;
    GRANT EXECUTE ON FUNCTION mp_im.enqueue_host_push_credential_alert(uuid,bigint,uuid,text,bigint) TO ab_im_app;
  END IF;
  IF to_regprocedure('mp_im.purge_revoked_p2p_peers(bigint)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_im.purge_revoked_p2p_peers(bigint) TO ab_im_worker;
  END IF;
  IF to_regprocedure('mp_im.invalidate_p2p_peer_proof(uuid,bigint,bigint,bigint,text)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_im.invalidate_p2p_peer_proof(uuid,bigint,bigint,bigint,text) TO ab_im_worker;
  END IF;
  IF to_regprocedure('mp_im.purge_revoked_p2p_peers_for_host(uuid,bigint,bigint)') IS NOT NULL THEN
    GRANT EXECUTE ON FUNCTION mp_im.purge_revoked_p2p_peers_for_host(uuid,bigint,bigint) TO ab_im_worker;
  END IF;
  IF to_regclass('ab_im.p2p_peer_revocation_events') IS NOT NULL THEN
    REVOKE INSERT, UPDATE, DELETE ON ab_im.p2p_peer_revocation_events FROM ab_im_app;
  END IF;
END $$;

-- Native membership is a core Auth concern, including installations without the IM schema.
DO $$ BEGIN
  IF to_regclass('mp_auth.native_user_host') IS NOT NULL THEN
    REVOKE ALL ON mp_auth.native_user_host FROM mp_auth_app;
  END IF;
END $$;
