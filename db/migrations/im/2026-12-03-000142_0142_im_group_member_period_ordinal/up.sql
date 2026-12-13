-- Message positions can be identical in distinct membership intervals.
-- PostgreSQL's constant default keeps every existing interval at ordinal zero without a row rewrite.
ALTER TABLE ab_im.group_member_period
  ADD COLUMN interval_ordinal bigint NOT NULL DEFAULT 0;

CREATE SEQUENCE ab_im.group_member_period_ordinal_seq AS bigint MINVALUE 1 NO CYCLE;
ALTER SEQUENCE ab_im.group_member_period_ordinal_seq OWNED BY ab_im.group_member_period.interval_ordinal;

ALTER TABLE ab_im.group_member_period
  ALTER COLUMN interval_ordinal SET DEFAULT nextval('ab_im.group_member_period_ordinal_seq'::regclass),
  ADD CONSTRAINT ck_group_member_period_ordinal CHECK (interval_ordinal >= 0);
ALTER TABLE ab_im.group_member_period DROP CONSTRAINT group_member_period_pkey;
ALTER TABLE ab_im.group_member_period ADD CONSTRAINT group_member_period_pkey
  PRIMARY KEY (app_id, peer_type, peer_id, user_id, joined_pts, interval_ordinal);

COMMENT ON COLUMN ab_im.group_member_period.interval_ordinal IS
  'Distinguishes intervals opened at the same message position; zero identifies an interval predating IM0142.';
