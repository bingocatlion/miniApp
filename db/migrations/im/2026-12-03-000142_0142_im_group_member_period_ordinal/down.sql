-- Restoring the old key fails atomically if doing so would discard distinct intervals.
ALTER TABLE ab_im.group_member_period DROP CONSTRAINT group_member_period_pkey;
ALTER TABLE ab_im.group_member_period ADD CONSTRAINT group_member_period_pkey
  PRIMARY KEY (app_id, peer_type, peer_id, user_id, joined_pts);
ALTER TABLE ab_im.group_member_period DROP COLUMN interval_ordinal;
