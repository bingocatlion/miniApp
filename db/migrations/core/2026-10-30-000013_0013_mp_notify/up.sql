-- 0013_mp_notify (db/schema.md §11, §13; ADR-0002: webhook_delivery unique (event_id, created_at), monthly partitions).
CREATE SCHEMA mp_notify;
CREATE TABLE mp_notify.webhook_delivery (id bigserial, tenant_id uuid NOT NULL, client_id text NOT NULL, event text NOT NULL, event_id uuid NOT NULL,
  payload jsonb NOT NULL, attempts int NOT NULL DEFAULT 0, next_attempt_at timestamptz NOT NULL DEFAULT now(), last_status int, state text NOT NULL DEFAULT 'pending'
  CHECK (state IN ('pending','delivered','failed','disabled')), created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (id, created_at), UNIQUE (event_id, created_at)) PARTITION BY RANGE (created_at);
CREATE INDEX ix_webhook_due ON mp_notify.webhook_delivery(next_attempt_at) WHERE state='pending';
SELECT mp_platform.ensure_month_partitions('mp_notify.webhook_delivery', 3);
CREATE TABLE mp_notify.inbox_item (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, surface text NOT NULL, recipient_user_id bigint NOT NULL, kind text NOT NULL,
  title_key text NOT NULL, params jsonb NOT NULL, link text, read_at timestamptz, created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ix_inbox_unread ON mp_notify.inbox_item(recipient_user_id, surface) WHERE read_at IS NULL;
CREATE TABLE mp_notify.mail_template (template text NOT NULL, locale text NOT NULL, tenant_id uuid NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000', subject text NOT NULL, body text NOT NULL, revision bigint NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (template, locale, tenant_id));
CREATE TABLE mp_notify.mail_queue (id bigserial PRIMARY KEY, tenant_id uuid, to_addr text NOT NULL, template text NOT NULL, locale text NOT NULL, params jsonb NOT NULL,
  state text NOT NULL DEFAULT 'pending', attempts int NOT NULL DEFAULT 0, next_attempt_at timestamptz NOT NULL DEFAULT now(),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
SELECT mp_platform.install_touch_triggers('mp_notify');
