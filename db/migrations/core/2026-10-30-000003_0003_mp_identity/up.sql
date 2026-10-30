-- 0003_mp_identity (db/schema.md §4).
CREATE SCHEMA mp_identity;
CREATE TABLE mp_identity.host_app (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL REFERENCES public.tenants(id),
  host_ref text NOT NULL UNIQUE, name text NOT NULL, platforms text[] NOT NULL, -- android,ios,harmony,web
  bundle_ids jsonb NOT NULL DEFAULT '{}', -- {android: pkg, ios: bundleId, harmony: bundleName}
  user_source text NOT NULL DEFAULT 'host' CHECK (user_source IN ('host','native')),
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','suspended','tombstoned')), revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (tenant_id, name));
CREATE TABLE mp_identity.host_app_key (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), host_app_id uuid NOT NULL REFERENCES mp_identity.host_app(id),
  host_key text NOT NULL UNIQUE,            -- hk_ + 24 base32
  secret_hash text NOT NULL,                -- argon2id
  sign_key_enc bytea NOT NULL,              -- HKDF(secret) HMAC key, KMS envelope
  environment mp_platform.environment NOT NULL DEFAULT 'production',
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','rotating','revoked')), expires_at timestamptz, last_used_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_identity.host_app_admin (host_app_id uuid NOT NULL REFERENCES mp_identity.host_app(id), user_id bigint NOT NULL REFERENCES public.users(id),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (host_app_id, user_id));
CREATE TABLE mp_identity.push_credential (host_app_id uuid NOT NULL, provider text NOT NULL CHECK (provider IN ('apns','fcm','harmony')), credential_enc bytea NOT NULL, revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (host_app_id, provider));  -- feature im (ADR-0001: implemented by mp-im)
CREATE INDEX ix_host_key_lookup ON mp_identity.host_app_key(host_key) WHERE state <> 'revoked';
SELECT mp_platform.install_touch_triggers('mp_identity');
