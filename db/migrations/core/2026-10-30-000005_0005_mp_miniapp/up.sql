-- 0005_mp_miniapp (db/schema.md §6). pg_trgm is a trusted extension (created by the owner, not a superuser);
-- down.sql leaves it installed because other objects may use it.
CREATE SCHEMA mp_miniapp;
CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;
CREATE TABLE mp_miniapp.miniapp (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL REFERENCES public.tenants(id),
  org_id uuid NOT NULL REFERENCES mp_developer.developer_org(id),
  app_id text NOT NULL UNIQUE,              -- mp_app_<base32>
  app_alias text, name text NOT NULL, icon_file_id uuid, category text, description text,
  state text NOT NULL DEFAULT 'draft' CHECK (state IN ('draft','active','suspended','tombstoned')),
  listing text NOT NULL DEFAULT 'unlisted' CHECK (listing IN ('unlisted','listed','delisted','tenant_offline','platform_offline')),
  listing_reason text, capabilities jsonb NOT NULL DEFAULT '[]',
  requested_scopes text[] NOT NULL DEFAULT '{}', approved_scopes text[] NOT NULL DEFAULT '{}',
  app_secret_hash text, secret_rotated_at timestamptz, min_dimina_version text,
  revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (tenant_id, name), UNIQUE (tenant_id, app_alias));
CREATE INDEX ix_miniapp_org ON mp_miniapp.miniapp(tenant_id, org_id, state);
CREATE INDEX ix_miniapp_name_trgm ON mp_miniapp.miniapp USING gin (name public.gin_trgm_ops);
CREATE TABLE mp_miniapp.miniapp_i18n (miniapp_id uuid NOT NULL REFERENCES mp_miniapp.miniapp(id), locale text NOT NULL,
  name text NOT NULL, description text,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (miniapp_id, locale));
CREATE TABLE mp_miniapp.package_artifact (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL,
  storage_key text NOT NULL, sha256 mp_platform.sha256 NOT NULL, size_bytes bigint NOT NULL, main_size_bytes bigint NOT NULL,
  file_count int NOT NULL, app_config jsonb NOT NULL,
  pages text[] NOT NULL, subpackages jsonb NOT NULL DEFAULT '[]', compiler_version text, jssdk_version text,
  uploaded_by bigint NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_miniapp.miniapp_version (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL REFERENCES mp_miniapp.miniapp(id),
  version_name text NOT NULL, package_id uuid NOT NULL REFERENCES mp_miniapp.package_artifact(id),
  state text NOT NULL DEFAULT 'uploaded' CHECK (state IN ('uploaded','validating','invalid','dev','tenant_review','platform_review','approved','rejected','gray','online','superseded','rolled_back','offline')),
  release_notes text, declared_capabilities text[] NOT NULL DEFAULT '{}', declared_scopes text[] NOT NULL DEFAULT '{}',
  submitted_by bigint NOT NULL, submitted_at timestamptz, approved_at timestamptz, revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (miniapp_id, version_name));
CREATE INDEX ix_version_state ON mp_miniapp.miniapp_version(tenant_id, miniapp_id, state);
CREATE TABLE mp_miniapp.capability_request (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL,
  capabilities text[] NOT NULL, scopes text[] NOT NULL, purpose text NOT NULL, state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','approved','rejected')),
  decided_by bigint, decided_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_miniapp.alias_history (miniapp_id uuid NOT NULL, alias text NOT NULL, tenant_id uuid NOT NULL, released_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (tenant_id, alias));
CREATE TABLE mp_miniapp.scan_rule (id text PRIMARY KEY, severity text NOT NULL CHECK (severity IN ('fail','warn')), pattern jsonb NOT NULL, enabled boolean NOT NULL DEFAULT true, revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_miniapp.scan_report (
  version_id uuid PRIMARY KEY REFERENCES mp_miniapp.miniapp_version(id), result text NOT NULL CHECK (result IN ('pass','warn','fail')),
  findings jsonb NOT NULL DEFAULT '[]',   -- [{rule, severity, file, line, detail}]
  scanner_version text NOT NULL, finished_at timestamptz NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
SELECT mp_platform.install_touch_triggers('mp_miniapp');
