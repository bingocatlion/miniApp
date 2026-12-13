\set ON_ERROR_STOP on
BEGIN;
SET LOCAL ROLE ab_im_app;
SELECT set_config('ab.tenant_id','11111111-1111-4111-8111-111111111111',true);

DO $$
DECLARE
  key_name text;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM ab_im.group_member_period WHERE peer_id=17 AND interval_ordinal=0
      AND joined_pts=0 AND left_pts=0 AND state='left') THEN
    RAISE EXCEPTION 'legacy interval was not preserved at ordinal zero';
  END IF;
  IF (SELECT state FROM ab_im.group_member_period WHERE peer_id=17
      ORDER BY joined_pts DESC, interval_ordinal DESC LIMIT 1) <> 'joined' THEN
    RAISE EXCEPTION 'latest interval must be the new open interval';
  END IF;
  BEGIN
    INSERT INTO ab_im.group_member_period(app_id,peer_type,peer_id,user_id,joined_pts)
      VALUES (901,'chat',17,9007199254740993,0);
    RAISE EXCEPTION 'duplicate open membership was accepted';
  EXCEPTION WHEN unique_violation THEN
    GET STACKED DIAGNOSTICS key_name = CONSTRAINT_NAME;
    IF key_name <> 'uq_group_member_period__open' THEN RAISE; END IF;
  END;

  PERFORM set_config('ab.tenant_id','22222222-2222-4222-8222-222222222222',true);
  IF EXISTS (SELECT 1 FROM ab_im.group_member_period WHERE peer_id=17) THEN
    RAISE EXCEPTION 'other tenant could see the membership intervals';
  END IF;
  BEGIN
    INSERT INTO ab_im.group_member_period(app_id,peer_type,peer_id,user_id,joined_pts)
      VALUES (901,'chat',17,9007199254740994,0);
    RAISE EXCEPTION 'other tenant inserted a membership interval';
  EXCEPTION WHEN insufficient_privilege THEN
    NULL;
  END;
END $$;
ROLLBACK;
