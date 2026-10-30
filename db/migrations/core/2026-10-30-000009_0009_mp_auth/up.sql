-- 0009_mp_auth (db/schema.md §10, §11 revocation_job, §13; ADR-0002: access_token / device_session primary key
-- (token_hash, created_at) + index (token_hash), daily RANGE (created_at) partitions, 8 created here).
CREATE SCHEMA mp_auth;
CREATE TABLE mp_auth.mp_user (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL REFERENCES public.tenants(id),
  user_ref text NOT NULL UNIQUE, source text NOT NULL CHECK (source IN ('host','native')),
  host_app_id uuid, host_user_id text,       -- required when source=host
  login_id text, login_id_kind text CHECK (login_id_kind IN ('phone','email')), password_hash text,  -- source=native
  nickname text, avatar_file_id uuid, locale text, phone_e164 text, email text,
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','banned','deleted')), deleted_at timestamptz, revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (tenant_id, host_app_id, host_user_id), UNIQUE (tenant_id, login_id_kind, login_id));
CREATE TABLE mp_auth.openid_mapping (user_id uuid NOT NULL REFERENCES mp_auth.mp_user(id), miniapp_id uuid NOT NULL, openid text NOT NULL UNIQUE,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (user_id, miniapp_id));
CREATE TABLE mp_auth.unionid_mapping (user_id uuid NOT NULL, org_id uuid NOT NULL, unionid text NOT NULL UNIQUE,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (user_id, org_id));
CREATE TABLE mp_auth.scope_catalog (scope text PRIMARY KEY, title_i18n jsonb NOT NULL, description_i18n jsonb NOT NULL, consent_required boolean NOT NULL,
  reconfirm_each_time boolean NOT NULL DEFAULT false, tenant_disableable boolean NOT NULL, deprecated boolean NOT NULL DEFAULT false, min_auth_tier text NOT NULL DEFAULT 'basic', revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_auth.oauth_client (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL REFERENCES mp_miniapp.miniapp(id),
  environment mp_platform.environment NOT NULL, client_id text NOT NULL,
  secret_hash text, secret_rotated_at timestamptz, token_endpoint_auth_method text NOT NULL DEFAULT 'client_secret_basic'
    CHECK (token_endpoint_auth_method IN ('client_secret_basic','client_secret_post','private_key_jwt')),
  jwks jsonb, redirect_uris text[] NOT NULL DEFAULT '{}', allowed_domains jsonb NOT NULL DEFAULT '{}', -- {request:[],upload:[],download:[],socket:[]}
  ip_allowlist cidr[] NOT NULL DEFAULT '{}', webhook_url text, webhook_secret_enc bytea, webhook_events text[] NOT NULL DEFAULT '{}',
  webhook_disabled_at timestamptz, webhook_consecutive_failures int NOT NULL DEFAULT 0,
  revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (miniapp_id, environment), UNIQUE (client_id));
CREATE TABLE mp_auth.consent (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, user_id uuid NOT NULL REFERENCES mp_auth.mp_user(id),
  miniapp_id uuid NOT NULL, scopes text[] NOT NULL, granted_at timestamptz NOT NULL DEFAULT now(), revoked_at timestamptz, revoked_by text,
  last_used_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (user_id, miniapp_id));
CREATE TABLE mp_auth.device_key (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, host_app_id uuid NOT NULL, device_hash mp_platform.sha256 NOT NULL,
  public_key bytea NOT NULL, user_id uuid, platform text, sdk_version text, state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','revoked')),
  last_seen_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (host_app_id, device_hash));
-- SDK device session (Authorization: Device mpdv_…)
CREATE TABLE mp_auth.device_session (
  token_hash mp_platform.sha256 NOT NULL, tenant_id uuid NOT NULL, device_key_id uuid NOT NULL REFERENCES mp_auth.device_key(id),
  user_id uuid, host_session_id uuid,
  expires_at timestamptz NOT NULL, revoked_at timestamptz, created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (token_hash, created_at)) PARTITION BY RANGE (created_at);
CREATE INDEX ix_device_session_token ON mp_auth.device_session(token_hash);
CREATE INDEX ix_device_session_device ON mp_auth.device_session(device_key_id);
SELECT mp_platform.ensure_day_partitions('mp_auth.device_session', 8);
CREATE TABLE mp_auth.authorization_code (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), code_hash mp_platform.sha256 NOT NULL UNIQUE, tenant_id uuid NOT NULL,
  user_id uuid NOT NULL, client_id text NOT NULL, device_key_id uuid NOT NULL, scopes text[] NOT NULL,
  code_challenge text NOT NULL CHECK (code_challenge ~ '^[A-Za-z0-9_-]{43}$'), code_challenge_method text NOT NULL DEFAULT 'S256' CHECK (code_challenge_method='S256'),
  nonce text, redirect_uri text, state text NOT NULL DEFAULT 'issued' CHECK (state IN ('issued','consumed','expired')), expires_at timestamptz NOT NULL, consumed_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_code_ttl CHECK (expires_at <= created_at + interval '60 seconds'));
CREATE TABLE mp_auth.refresh_family (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, user_id uuid, client_id text NOT NULL,
  origin_code_id uuid,   -- authorization code replay revokes the whole family
  device_key_id uuid, generation int NOT NULL DEFAULT 0, created_at timestamptz NOT NULL DEFAULT now(), absolute_expires_at timestamptz NOT NULL,
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','revoked')), revoked_reason text);
CREATE TABLE mp_auth.access_token (
  token_hash mp_platform.sha256 NOT NULL, tenant_id uuid NOT NULL, kind text NOT NULL CHECK (kind IN ('user','client')),
  user_id uuid, client_id text NOT NULL, scopes text[] NOT NULL, refresh_family_id uuid, generation int,
  expires_at timestamptz NOT NULL, revoked_at timestamptz, created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (token_hash, created_at)) PARTITION BY RANGE (created_at);
CREATE INDEX ix_access_token_token ON mp_auth.access_token(token_hash);
CREATE INDEX ix_access_token_family ON mp_auth.access_token(refresh_family_id);
SELECT mp_platform.ensure_day_partitions('mp_auth.access_token', 8);
CREATE TABLE mp_auth.refresh_token (token_hash mp_platform.sha256 PRIMARY KEY, family_id uuid NOT NULL REFERENCES mp_auth.refresh_family(id), generation int NOT NULL,
  expires_at timestamptz NOT NULL, used_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (family_id, generation));
CREATE TABLE mp_auth.mfa_challenge (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), subject_kind text NOT NULL, subject_id text NOT NULL, method text NOT NULL,
  code_hash mp_platform.sha256, expires_at timestamptz NOT NULL, verified_at timestamptz, attempts int NOT NULL DEFAULT 0,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_auth.sign_in_throttle (subject text PRIMARY KEY, failures int NOT NULL DEFAULT 0, locked_until timestamptz, updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_auth.signing_key (kid text PRIMARY KEY, tenant_id uuid, alg text NOT NULL DEFAULT 'RS256', public_jwk jsonb NOT NULL, kms_ref text NOT NULL,
  state text NOT NULL CHECK (state IN ('next','current','retired')), activated_at timestamptz, retired_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
-- revocation fan-out (webhook, cache invalidation); listed in schema.md §11
CREATE TABLE mp_auth.revocation_job (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, reason text NOT NULL, scope jsonb NOT NULL, state text NOT NULL DEFAULT 'pending', created_at timestamptz NOT NULL DEFAULT now(), done_at timestamptz);
SELECT mp_platform.install_touch_triggers('mp_auth');
