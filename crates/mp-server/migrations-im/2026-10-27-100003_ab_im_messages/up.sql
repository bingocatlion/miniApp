-- S4-C05 (P2-IM, 2026-10-27): protocol_messages AB extension columns (sender, edit, tombstone, A2A causation
-- envelope ADR-0015) and the send idempotency registry im_send_dedup (detailed-design/db/migrations 0003_im).
-- Writers generate protocol_messages.id with Uuid::now_v7 and write im_send_dedup in the same transaction:
-- the same (app, sender, client_message_id) with the same content_hash returns the first message; a different
-- content_hash is REQUEST_CONFLICT (DieselMessageRepository::create_idempotent).

ALTER TABLE ab_im.protocol_messages
  ADD COLUMN client_message_id text CONSTRAINT ck_protocol_messages_client_message_id CHECK (char_length(client_message_id) BETWEEN 1 AND 64),
  ADD COLUMN sender_kind text NOT NULL DEFAULT 'human' CONSTRAINT ck_protocol_messages_sender_kind CHECK (sender_kind IN ('human', 'bot', 'system')),
  ADD COLUMN bot_identity_ref text,
  ADD COLUMN content_hash ab_platform.sha256,
  ADD COLUMN content_state text NOT NULL DEFAULT 'live' CONSTRAINT ck_protocol_messages_content_state CHECK (content_state IN ('live', 'tombstoned')),
  ADD COLUMN revision integer NOT NULL DEFAULT 0 CONSTRAINT ck_protocol_messages_revision CHECK (revision >= 0),
  ADD COLUMN edited_at timestamp with time zone,
  ADD COLUMN member_revision bigint NOT NULL DEFAULT 0,
  ADD COLUMN route_epoch integer NOT NULL DEFAULT 0,
  ADD COLUMN is_test boolean NOT NULL DEFAULT false,
  ADD COLUMN causation_ref text,
  ADD COLUMN root_trigger_ref text,
  ADD COLUMN hop_count smallint NOT NULL DEFAULT 0 CONSTRAINT ck_protocol_messages_hop_count CHECK (hop_count BETWEEN 0 AND 4),
  ADD COLUMN origin_run_ref uuid,
  ADD COLUMN intent text NOT NULL DEFAULT 'none' CONSTRAINT ck_protocol_messages_intent CHECK (intent IN ('none', 'reply', 'handoff')),
  ADD COLUMN deletion_generation bigint NOT NULL DEFAULT 0,
  ADD COLUMN tombstoned_at timestamp with time zone;
-- Rows written before the alignment: the message id is their client id, the hash is the content digest.
UPDATE ab_im.protocol_messages
   SET client_message_id = id::text,
       content_hash = sha256(convert_to(content, 'UTF8'))
 WHERE client_message_id IS NULL OR content_hash IS NULL;
ALTER TABLE ab_im.protocol_messages
  ALTER COLUMN client_message_id SET NOT NULL,
  ALTER COLUMN content_hash SET NOT NULL,
  ADD CONSTRAINT ck_protocol_messages_bot_identity CHECK ((sender_kind = 'bot') = (bot_identity_ref IS NOT NULL)),
  ADD CONSTRAINT ck_protocol_messages_edited CHECK ((revision = 0) = (edited_at IS NULL));

-- AB extension table: send idempotency registry (written in the protocol_messages transaction).
CREATE TABLE ab_im.im_send_dedup (
  app_id                   bigint NOT NULL,
  sender_protocol_user_id  bigint NOT NULL,
  client_message_id        text NOT NULL CONSTRAINT ck_im_send_dedup_client_message_id CHECK (char_length(client_message_id) BETWEEN 1 AND 64),
  content_hash             ab_platform.sha256 NOT NULL,
  msg_uid                  uuid NOT NULL,
  target_type              character varying(64) NOT NULL,
  target_id                character varying(255) NOT NULL,
  protocol_message_id      integer NOT NULL,
  accepted_at              timestamp with time zone NOT NULL DEFAULT now(),
  PRIMARY KEY (app_id, sender_protocol_user_id, client_message_id),
  CONSTRAINT uq_im_send_dedup__msg_uid UNIQUE (msg_uid),
  CONSTRAINT uq_im_send_dedup__target_message UNIQUE (app_id, target_type, target_id, protocol_message_id)
);
COMMENT ON TABLE ab_im.im_send_dedup IS 'catalog:im_send_dedup R19 — AB extension: (app,sender,client_message_id) idempotency (client string ≤64); stable msg_uid across route changes. Scylla: gap, see storage-parity.';
CREATE TRIGGER tg_im_send_dedup_immutable BEFORE UPDATE ON ab_im.im_send_dedup FOR EACH ROW EXECUTE FUNCTION ab_platform.forbid_update();
