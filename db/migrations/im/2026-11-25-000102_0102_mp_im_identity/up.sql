-- F5 platform mappings and the reserved customer-service and notification sessions.
-- The migration runner installs the existing per-domain grants and tenant policies.
CREATE SCHEMA mp_im;

CREATE TABLE mp_im.user_map (
  mp_user_id uuid PRIMARY KEY,
  tenant_id uuid NOT NULL,
  im_user_id bigint NOT NULL UNIQUE CHECK (im_user_id > 0),
  created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE mp_im.miniapp_bot (
  miniapp_id uuid NOT NULL,
  im_app_id bigint NOT NULL CHECK (im_app_id > 0),
  tenant_id uuid NOT NULL,
  im_user_id bigint NOT NULL UNIQUE CHECK (im_user_id > 0),
  PRIMARY KEY (miniapp_id, im_app_id)
);

CREATE TABLE mp_im.session (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(),
  tenant_id uuid NOT NULL,
  miniapp_id uuid NOT NULL,
  user_id uuid NOT NULL,
  kind text NOT NULL CHECK (kind IN ('support', 'notify')),
  im_chat_id bigint NOT NULL CHECK (im_chat_id > 0),
  state text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'closed', 'banned')),
  last_message_at timestamptz,
  UNIQUE (miniapp_id, user_id, kind)
);
