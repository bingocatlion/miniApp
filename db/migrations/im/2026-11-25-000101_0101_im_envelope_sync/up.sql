-- Message envelope v2 synchronization, adapted from zymi-windows 8c416d5.
-- The platform migration runner applies ab_im grants and tenant RLS after DDL.
-- Separate counters allow the legacy queues and v2 queues to run alongside each other.

CREATE TABLE ab_im.im_sync_sessions (
  tenant_id       uuid NOT NULL,
  app_id          bigint NOT NULL CHECK (app_id > 0),
  user_id         bigint NOT NULL CHECK (user_id > 0),
  device_id       bigint NOT NULL CHECK (device_id > 0),
  auth_session_id uuid NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  first_state_at  timestamptz,
  last_seen_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (tenant_id, app_id, user_id, device_id, auth_session_id),
  FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id),
  CHECK (last_seen_at >= created_at),
  CHECK (first_state_at IS NULL OR first_state_at >= created_at)
);
CREATE INDEX ix_im_sync_sessions_unsynced ON ab_im.im_sync_sessions (created_at)
  WHERE first_state_at IS NULL;
CREATE INDEX ix_im_sync_sessions_seen ON ab_im.im_sync_sessions (last_seen_at);
CREATE TRIGGER tg_im_sync_sessions_first_state_once BEFORE UPDATE OF first_state_at ON ab_im.im_sync_sessions
  FOR EACH ROW EXECUTE FUNCTION ab_im.guard_set_once('first_state_at');
CREATE TRIGGER tg_im_sync_sessions_seen_monotonic BEFORE UPDATE OF last_seen_at ON ab_im.im_sync_sessions
  FOR EACH ROW EXECUTE FUNCTION ab_im.guard_monotonic('last_seen_at');

CREATE TABLE ab_im.im_device_qts (
  tenant_id  uuid NOT NULL,
  app_id     bigint NOT NULL CHECK (app_id > 0),
  user_id    bigint NOT NULL CHECK (user_id > 0),
  device_id  bigint NOT NULL CHECK (device_id > 0),
  last_qts   bigint NOT NULL DEFAULT 0 CHECK (last_qts >= 0),
  acked_qts  bigint NOT NULL DEFAULT 0 CHECK (acked_qts >= 0 AND acked_qts <= last_qts),
  updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (tenant_id, app_id, user_id, device_id),
  FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id)
);
CREATE TRIGGER tg_im_device_qts_monotonic BEFORE UPDATE OF last_qts, acked_qts ON ab_im.im_device_qts
  FOR EACH ROW EXECUTE FUNCTION ab_im.guard_monotonic('last_qts', 'acked_qts');

-- One payload can be referenced by multiple delivery devices in the same app.
CREATE TABLE ab_im.im_qts_payloads (
  tenant_id       uuid NOT NULL,
  app_id          bigint NOT NULL CHECK (app_id > 0),
  payload_id      bigint GENERATED ALWAYS AS IDENTITY,
  kind            smallint NOT NULL CHECK (kind IN (1, 2, 4)),
  conversation_id text,
  conv_seq        bigint CHECK (conv_seq > 0),
  sender_user_id  bigint NOT NULL CHECK (sender_user_id >= 0),
  sender_device_id bigint NOT NULL DEFAULT 0 CHECK (sender_device_id >= 0),
  random_id       bigint,
  relation_kind   smallint,
  target_author_user_id bigint,
  target_random_id bigint,
  is_timeline     boolean NOT NULL DEFAULT false,
  txn_id          text,
  event_type      text,
  body            bytea NOT NULL CHECK (octet_length(body) <= 1048576),
  date_ms         bigint NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  expires_at      timestamptz NOT NULL,
  PRIMARY KEY (tenant_id, app_id, payload_id),
  FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id),
  CHECK (kind <> 1 OR
    (conversation_id IS NOT NULL AND conv_seq IS NOT NULL AND random_id IS NOT NULL AND relation_kind IS NOT NULL)),
  CHECK (kind <> 2 OR (txn_id IS NOT NULL AND event_type IS NOT NULL)),
  CHECK (expires_at > created_at)
);
CREATE UNIQUE INDEX uq_im_qts_payloads_message
  ON ab_im.im_qts_payloads (tenant_id, app_id, conversation_id, sender_user_id, random_id) WHERE kind = 1;
CREATE INDEX ix_im_qts_payloads_expires ON ab_im.im_qts_payloads (expires_at);

CREATE TABLE ab_im.im_qts_entries (
  tenant_id       uuid NOT NULL,
  app_id          bigint NOT NULL,
  user_id         bigint NOT NULL,
  device_id       bigint NOT NULL,
  qts             bigint NOT NULL CHECK (qts > 0),
  kind            smallint NOT NULL CHECK (kind IN (1, 2, 3, 4)),
  payload_id      bigint,
  sender_user_id  bigint NOT NULL DEFAULT 0 CHECK (sender_user_id >= 0),
  conversation_id text,
  conv_seq        bigint CHECK (conv_seq > 0),
  gap             bytea CHECK (octet_length(gap) <= 1048576),
  date_ms         bigint NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  expires_at      timestamptz NOT NULL,
  PRIMARY KEY (tenant_id, app_id, user_id, device_id, qts),
  FOREIGN KEY (tenant_id, app_id, user_id, device_id)
    REFERENCES ab_im.im_device_qts (tenant_id, app_id, user_id, device_id) ON DELETE CASCADE,
  FOREIGN KEY (tenant_id, app_id, payload_id)
    REFERENCES ab_im.im_qts_payloads (tenant_id, app_id, payload_id),
  CHECK ((kind = 3 AND payload_id IS NULL AND gap IS NOT NULL)
      OR (kind <> 3 AND payload_id IS NOT NULL AND gap IS NULL)),
  CHECK (expires_at > created_at)
);
CREATE INDEX ix_im_qts_entries_payload ON ab_im.im_qts_entries (tenant_id, app_id, payload_id)
  WHERE payload_id IS NOT NULL;
CREATE INDEX ix_im_qts_entries_expires ON ab_im.im_qts_entries (expires_at) WHERE kind <> 3;

CREATE TABLE ab_im.im_state_counters (
  tenant_id uuid NOT NULL,
  app_id    bigint NOT NULL CHECK (app_id > 0),
  user_id   bigint NOT NULL CHECK (user_id > 0),
  seq       bigint NOT NULL DEFAULT 0 CHECK (seq >= 0),
  seq_floor bigint NOT NULL DEFAULT 0 CHECK (seq_floor >= 0 AND seq_floor <= seq),
  entries   integer NOT NULL DEFAULT 0 CHECK (entries >= 0),
  PRIMARY KEY (tenant_id, app_id, user_id),
  FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id)
);
CREATE TRIGGER tg_im_state_counters_monotonic BEFORE UPDATE OF seq, seq_floor ON ab_im.im_state_counters
  FOR EACH ROW EXECUTE FUNCTION ab_im.guard_monotonic('seq', 'seq_floor');

CREATE TABLE ab_im.im_state_entries (
  tenant_id  uuid NOT NULL,
  app_id     bigint NOT NULL,
  user_id    bigint NOT NULL,
  entity_key text NOT NULL CHECK (char_length(entity_key) BETWEEN 1 AND 200),
  seq        bigint NOT NULL CHECK (seq > 0),
  removed    boolean NOT NULL DEFAULT false,
  data       bytea CHECK (octet_length(data) <= 65536),
  rev        bigint NOT NULL CHECK (rev >= 0),
  updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (tenant_id, app_id, user_id, entity_key),
  UNIQUE (tenant_id, app_id, user_id, seq),
  FOREIGN KEY (tenant_id, app_id, user_id)
    REFERENCES ab_im.im_state_counters (tenant_id, app_id, user_id) ON DELETE CASCADE,
  CHECK (NOT removed OR data IS NULL)
);
CREATE INDEX ix_im_state_entries_tombstones ON ab_im.im_state_entries (updated_at) WHERE removed;
