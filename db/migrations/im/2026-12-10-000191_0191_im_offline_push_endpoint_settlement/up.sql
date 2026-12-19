ALTER TABLE ab_im.im_offline_push_intents
    ADD COLUMN settled_endpoints text[] NOT NULL DEFAULT '{}';
