-- 0002_mp_saas (db/schema.md §3). Implicit created_at/updated_at (header of schema.md) are written out.
CREATE SCHEMA mp_saas;
CREATE TABLE mp_saas.tenant_plan (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), name text NOT NULL UNIQUE, is_default boolean NOT NULL DEFAULT false,
  max_host_apps int, max_orgs int, max_seats int, max_miniapps int,
  max_main_pkg_mb int NOT NULL DEFAULT 4, max_total_pkg_mb int NOT NULL DEFAULT 20, storage_quota_gb int NOT NULL DEFAULT 10,
  review_mode text NOT NULL DEFAULT 'tenant_then_platform' CHECK (review_mode IN ('platform_only','tenant_then_platform','tenant_only')),
  platform_sample_ratio int NOT NULL DEFAULT 20 CHECK (platform_sample_ratio BETWEEN 0 AND 100),
  search_tier text NOT NULL DEFAULT 'keyword' CHECK (search_tier IN ('none','keyword','multilingual','vector')),
  analytics_retention_days int NOT NULL DEFAULT 90, custom_domain boolean NOT NULL DEFAULT false, branding boolean NOT NULL DEFAULT false,
  max_locales int NOT NULL DEFAULT 1, file_quota_gb int NOT NULL DEFAULT 1, max_file_mb int NOT NULL DEFAULT 50,
  im_tier text NOT NULL DEFAULT 'none' CHECK (im_tier IN ('none','support','group')), max_messages_month bigint,
  auth_tier text NOT NULL DEFAULT 'basic' CHECK (auth_tier IN ('basic','standard','enterprise')), max_media_jobs_month int,
  rate_limit_rpm int NOT NULL DEFAULT 600, audit_retention_days int NOT NULL DEFAULT 365, max_devices_per_user int NOT NULL DEFAULT 10,
  revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_saas.tenant_settings (
  tenant_id uuid PRIMARY KEY REFERENCES public.tenants(id),
  review_mode_override text CHECK (review_mode_override IN ('platform_only','tenant_then_platform','tenant_only')),
  branding jsonb NOT NULL DEFAULT '{}', -- {logo_file_id, primary_color, app_name}
  auth_policy jsonb NOT NULL DEFAULT '{}', -- {disabled_scopes[], force_mfa_roles[], user_source: 'host'|'native'}
  notify_channels jsonb NOT NULL DEFAULT '{}', revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_saas.tenant_domain (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL REFERENCES public.tenants(id),
  kind text NOT NULL CHECK (kind IN ('console','auth_issuer')), domain text NOT NULL UNIQUE,
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','verified','active','disabled')),
  verify_token text NOT NULL, verified_at timestamptz, cert_ref text,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_saas.tenant_application (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), company text NOT NULL, contact_name text NOT NULL, contact_email text NOT NULL,
  contact_phone text, plan_id uuid REFERENCES mp_saas.tenant_plan(id), note text,
  state text NOT NULL DEFAULT 'submitted' CHECK (state IN ('submitted','approved','rejected')), decided_by uuid, decided_at timestamptz, tenant_id uuid,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_saas.tenant_i18n_override (tenant_id uuid NOT NULL, locale text NOT NULL, key text NOT NULL, value text NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (tenant_id, locale, key));
CREATE TABLE mp_saas.featured_slot (tenant_id uuid NOT NULL REFERENCES public.tenants(id), slot text NOT NULL, host_app_id uuid, items jsonb NOT NULL DEFAULT '[]', revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (tenant_id, slot));
-- period is part of the primary key, so PostgreSQL makes it NOT NULL.
CREATE TABLE mp_saas.quota_usage (tenant_id uuid NOT NULL, quota text NOT NULL, used bigint NOT NULL DEFAULT 0, period date,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (tenant_id, quota, period));
SELECT mp_platform.install_touch_triggers('mp_saas');
