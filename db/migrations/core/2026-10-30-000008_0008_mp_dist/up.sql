-- 0008_mp_dist (db/schema.md §9).
CREATE SCHEMA mp_dist;
CREATE TABLE mp_dist.host_session (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, host_app_id uuid NOT NULL,
  host_user_id text NOT NULL, token_hash mp_platform.sha256 NOT NULL UNIQUE, expires_at timestamptz NOT NULL, user_id uuid,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
-- kept for code2session compatibility; v1 reuses mp_auth.authorization_code and does not use this table
CREATE TABLE mp_dist.login_code (
  code_hash mp_platform.sha256 PRIMARY KEY, tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, user_id uuid NOT NULL,
  expires_at timestamptz NOT NULL, consumed_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_dist.manifest_token (token_hash mp_platform.sha256 PRIMARY KEY, tenant_id uuid NOT NULL, host_app_id uuid NOT NULL, device_key_id uuid NOT NULL,
  expires_at timestamptz NOT NULL, revoked_at timestamptz, last_used_at timestamptz, created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ix_manifest_token_device ON mp_dist.manifest_token(device_key_id);
CREATE TABLE mp_dist.launch_ticket (ticket_hash mp_platform.sha256 PRIMARY KEY, tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, device_key_id uuid NOT NULL,
  expires_at timestamptz NOT NULL, created_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_dist.sdk_event_inbox (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, host_app_id uuid NOT NULL, received_at timestamptz NOT NULL DEFAULT now(),
  batch jsonb NOT NULL, processed_at timestamptz);
SELECT mp_platform.install_touch_triggers('mp_dist');
