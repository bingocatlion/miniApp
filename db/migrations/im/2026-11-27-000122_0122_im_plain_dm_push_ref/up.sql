-- An opaque identifier shared by both participants and stable across push retries.
ALTER TABLE ab_im.im_conversations
    ADD COLUMN push_ref uuid NOT NULL DEFAULT mp_platform.uuid_v7(),
    ADD CONSTRAINT uq_im_conversations_push_ref UNIQUE (push_ref);
