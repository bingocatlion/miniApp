-- S4-C14 (P2-IM, 2026-10-27): durable fanout tables (F2-B algorithms/02-fanout) and per-user message hiding
-- ("delete for me", user decision 2026-10-27; closes the D7 gap).
-- Push first-attempt durability (D6): user decision 2026-10-27 accepts that only failed attempts are persisted
-- (external_push_failures); no push outbox table is added.

CREATE TABLE ab_im.delivery_outbox (
  id                       uuid PRIMARY KEY DEFAULT ab_platform.uuid_v7(),
  tenant_id                uuid NOT NULL,
  app_id                   bigint NOT NULL,
  msg_uid                  uuid NOT NULL,
  recipient_user_id        bigint NOT NULL,
  delivery_kind            text NOT NULL CONSTRAINT ck_delivery_outbox_kind CHECK (delivery_kind IN ('mailbox', 'channel_notify', 'host_bridge')),
  state                    text NOT NULL DEFAULT 'queued' CONSTRAINT ck_delivery_outbox_state
                             CHECK (state IN ('queued', 'claimed', 'delivered', 'suppressed', 'retry', 'unknown')),
  attempts                 integer NOT NULL DEFAULT 0,
  next_attempt_at          timestamp with time zone NOT NULL DEFAULT now(),
  created_at               timestamp with time zone NOT NULL DEFAULT now(),
  updated_at               timestamp with time zone NOT NULL DEFAULT now(),
  CONSTRAINT uq_delivery_outbox__msg_recipient_kind UNIQUE (msg_uid, recipient_user_id, delivery_kind)
);
COMMENT ON TABLE ab_im.delivery_outbox IS 'catalog:delivery_outbox R19 — AB extension: fanout uses the send-time recipient plan; suppression also leaves a receipt. Scylla: gap, see storage-parity.';
CREATE INDEX ix_delivery_outbox__due ON ab_im.delivery_outbox (next_attempt_at) WHERE state IN ('queued', 'retry');

CREATE TABLE ab_im.fanout_job (
  id                       uuid PRIMARY KEY DEFAULT ab_platform.uuid_v7(),
  tenant_id                uuid NOT NULL,
  app_id                   bigint NOT NULL,
  peer_type                character varying(20) NOT NULL CONSTRAINT ck_fanout_job_peer_type CHECK (peer_type::text IN ('user'::text, 'chat'::text, 'channel'::text)),
  peer_id                  bigint NOT NULL,
  msg_uid                  uuid NOT NULL,
  protocol_message_id      bigint NOT NULL,
  route                    text NOT NULL CONSTRAINT ck_fanout_job_route CHECK (route IN ('user', 'channel')),
  recipient_snapshot       bigint[],
  snapshot_ref             uuid,
  cursor                   integer NOT NULL DEFAULT 0 CONSTRAINT ck_fanout_job_cursor CHECK (cursor >= 0),
  state                    text NOT NULL DEFAULT 'pending' CONSTRAINT ck_fanout_job_state CHECK (state IN ('pending', 'running', 'done')),
  created_at               timestamp with time zone NOT NULL DEFAULT now(),
  updated_at               timestamp with time zone NOT NULL DEFAULT now(),
  CONSTRAINT uq_fanout_job__msg_uid UNIQUE (msg_uid),
  CONSTRAINT ck_fanout_job_snapshot CHECK (route <> 'user' OR ((recipient_snapshot IS NULL) <> (snapshot_ref IS NULL)))
);
COMMENT ON TABLE ab_im.fanout_job IS 'Supporting table of catalog:delivery_outbox R19 — AB extension: fanout job per accepted message with the send-time recipient snapshot (F2-B 02). Scylla: gap, see storage-parity.';
CREATE INDEX ix_fanout_job__open ON ab_im.fanout_job (app_id, peer_type, peer_id, protocol_message_id) WHERE state <> 'done';
CREATE TRIGGER tg_fanout_job_transition BEFORE UPDATE OF state ON ab_im.fanout_job FOR EACH ROW
  EXECUTE FUNCTION ab_platform.guard_transition('state', 'pending>running', 'running>done', 'running>pending');
CREATE TRIGGER tg_fanout_job_monotonic BEFORE UPDATE ON ab_im.fanout_job FOR EACH ROW
  EXECUTE FUNCTION ab_platform.guard_monotonic('cursor');

CREATE TABLE ab_im.fanout_lane (
  tenant_id                uuid NOT NULL,
  app_id                   bigint NOT NULL,
  peer_type                character varying(20) NOT NULL CONSTRAINT ck_fanout_lane_peer_type CHECK (peer_type::text IN ('user'::text, 'chat'::text, 'channel'::text)),
  peer_id                  bigint NOT NULL,
  holder                   text,
  epoch                    bigint NOT NULL DEFAULT 0,
  expires_at               timestamp with time zone,
  next_message_id          bigint NOT NULL DEFAULT 1,
  updated_at               timestamp with time zone NOT NULL DEFAULT now(),
  PRIMARY KEY (app_id, peer_type, peer_id)
);
COMMENT ON TABLE ab_im.fanout_lane IS 'Supporting table of catalog:delivery_outbox R19 — AB extension: per-conversation fanout lane lease; epoch fencing token, next_message_id in order (F2-B 02). Scylla: gap, see storage-parity.';
CREATE TRIGGER tg_fanout_lane_monotonic BEFORE UPDATE ON ab_im.fanout_lane FOR EACH ROW
  EXECUTE FUNCTION ab_platform.guard_monotonic('epoch', 'next_message_id');

-- Per-user message hiding ("delete for me"): the message stays for every other participant; history reads of
-- user_id skip hidden msg_uids. Removed with the message (FK cascade) and on unhide.
CREATE TABLE ab_im.im_message_hidden (
  tenant_id                uuid NOT NULL,
  app_id                   bigint NOT NULL,
  user_id                  bigint NOT NULL,
  message_id               uuid NOT NULL CONSTRAINT fk_im_message_hidden__message REFERENCES ab_im.protocol_messages (id) ON DELETE CASCADE,
  hidden_at                timestamp with time zone NOT NULL DEFAULT now(),
  PRIMARY KEY (app_id, user_id, message_id)
);
COMMENT ON TABLE ab_im.im_message_hidden IS 'catalog:im_message R19 — AB extension (user decision 2026-10-27): per-user hidden message (delete for me); history reads exclude hidden msg_uids of the reader. Scylla: uak.im_message_hidden (storage-parity).';
CREATE INDEX ix_im_message_hidden__message ON ab_im.im_message_hidden (message_id);

DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['delivery_outbox', 'fanout_job', 'fanout_lane', 'im_message_hidden'] LOOP
    EXECUTE format('CREATE TRIGGER %I BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.%I FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id()', 'tg_' || t || '_tenant', t);
    EXECUTE format('ALTER TABLE ab_im.%I ENABLE ALWAYS TRIGGER %I', t, 'tg_' || t || '_tenant');
  END LOOP;
END $$;
