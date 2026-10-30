-- 0004_mp_developer (db/schema.md §5).
CREATE SCHEMA mp_developer;
CREATE TABLE mp_developer.developer_org (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL REFERENCES public.tenants(id),
  org_ref text NOT NULL UNIQUE, name text NOT NULL, owner_user_id bigint NOT NULL REFERENCES public.users(id),
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','active','suspended','tombstoned')),
  profile jsonb NOT NULL DEFAULT '{}', -- company, license_file_id, contact
  revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (tenant_id, name));
CREATE TABLE mp_developer.developer_member (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), org_id uuid NOT NULL REFERENCES mp_developer.developer_org(id),
  user_id bigint NOT NULL REFERENCES public.users(id), role text NOT NULL CHECK (role IN ('owner','admin','editor','viewer')),
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','removed')),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (org_id, user_id));
CREATE UNIQUE INDEX ux_org_single_owner ON mp_developer.developer_member(org_id) WHERE role='owner' AND state='active';
CREATE TABLE mp_developer.member_invite (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), org_id uuid NOT NULL, email text NOT NULL, role text NOT NULL,
  token_hash mp_platform.sha256 NOT NULL UNIQUE, invited_by bigint NOT NULL, expires_at timestamptz NOT NULL,
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','accepted','expired','revoked')), accepted_user_id bigint,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
SELECT mp_platform.install_touch_triggers('mp_developer');
