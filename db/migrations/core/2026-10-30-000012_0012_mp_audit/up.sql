-- 0012_mp_audit (db/schema.md §11, §13; ADR-0002: audit_log PK (id, created_at), monthly partitions).
CREATE SCHEMA mp_audit;
CREATE TABLE mp_audit.audit_log (id bigserial, tenant_id uuid NOT NULL, surface text NOT NULL, actor_kind text NOT NULL, actor_id text NOT NULL,
  action text NOT NULL, resource_ref text NOT NULL, request_id uuid, before jsonb, after jsonb, ip inet, ua text, created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (id, created_at)) PARTITION BY RANGE (created_at);
CREATE INDEX ix_audit_tenant_time ON mp_audit.audit_log(tenant_id, created_at DESC);
CREATE INDEX ix_audit_resource ON mp_audit.audit_log(resource_ref, created_at DESC);
SELECT mp_platform.ensure_month_partitions('mp_audit.audit_log', 3);
CREATE TABLE mp_audit.approval (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, action text NOT NULL, resource_ref text NOT NULL, payload jsonb NOT NULL,
  requested_by bigint NOT NULL, approved_by bigint, state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','approved','rejected','expired','executed')),
  expires_at timestamptz NOT NULL, executed_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_two_person CHECK (approved_by IS NULL OR approved_by <> requested_by));
SELECT mp_platform.install_touch_triggers('mp_audit');
