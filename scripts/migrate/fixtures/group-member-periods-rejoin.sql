\set ON_ERROR_STOP on
BEGIN;
SET LOCAL ROLE ab_im_app;
SELECT set_config('ab.tenant_id','11111111-1111-4111-8111-111111111111',true);

INSERT INTO ab_im.group_member_period(app_id,peer_type,peer_id,user_id,joined_pts)
  VALUES (901,'chat',17,9007199254740993,0);

DO $$
BEGIN
  IF (SELECT count(*) FROM ab_im.group_member_period WHERE app_id=901 AND peer_type='chat'
      AND peer_id=17 AND user_id=9007199254740993 AND joined_pts=0) <> 2 THEN
    RAISE EXCEPTION 'rejoin must preserve both intervals without inventing a message position';
  END IF;
  IF (SELECT count(*) FROM ab_im.group_member_period WHERE app_id=901 AND peer_type='chat'
      AND peer_id=17 AND user_id=9007199254740993 AND state='joined' AND left_pts IS NULL) <> 1 THEN
    RAISE EXCEPTION 'rejoin must open exactly one interval';
  END IF;
END $$;
COMMIT;
