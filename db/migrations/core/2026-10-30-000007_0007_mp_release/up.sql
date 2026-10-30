-- 0007_mp_release (db/schema.md §8, §13; ADR-0002: release_event PK (id, created_at), monthly partitions).
CREATE SCHEMA mp_release;
CREATE SEQUENCE mp_release.version_code_seq AS bigint START 1000;
CREATE TABLE mp_release.release (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL REFERENCES mp_miniapp.miniapp(id),
  version_id uuid NOT NULL REFERENCES mp_miniapp.miniapp_version(id), version_code bigint NOT NULL UNIQUE DEFAULT nextval('mp_release.version_code_seq'),
  slot text NOT NULL CHECK (slot IN ('stable','candidate')), ratio int NOT NULL DEFAULT 100 CHECK (ratio BETWEEN 0 AND 100),
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','superseded','rolled_back')), created_by bigint NOT NULL,
  rolled_back_from uuid, note text,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE UNIQUE INDEX ux_release_slot ON mp_release.release(miniapp_id, slot) WHERE state='active';
-- create/rollout/full/rollback/delist/relist/force_offline/restore (append-only)
CREATE TABLE mp_release.release_event (id bigserial, tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, release_id uuid, kind text NOT NULL,
  payload jsonb NOT NULL DEFAULT '{}', actor_id bigint, created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (id, created_at)) PARTITION BY RANGE (created_at);
SELECT mp_platform.ensure_month_partitions('mp_release.release_event', 3);
CREATE TABLE mp_release.miniapp_host_binding (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, host_app_id uuid NOT NULL REFERENCES mp_identity.host_app(id),
  state text NOT NULL DEFAULT 'requested' CHECK (state IN ('requested','approved','rejected','revoked')), decided_by bigint, decided_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (miniapp_id, host_app_id));
SELECT mp_platform.install_touch_triggers('mp_release');
