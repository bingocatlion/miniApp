\set ON_ERROR_STOP on
BEGIN;

INSERT INTO mp_auth.mp_user
    (id,tenant_id,user_ref,source,host_app_id,host_user_id,nickname,state)
SELECT ('66666666-6666-4666-8666-' || lpad(user_id::text,12,'0'))::uuid,
       '11111111-1111-4111-8111-111111111111','user_group_history_' || user_id,'host',
       '33333333-3333-4333-8333-333333333333','history_subject_' || user_id,'Fixture user',
       CASE WHEN user_id = 44 THEN 'banned' ELSE 'active' END
FROM generate_series(41,45) AS user_id;

INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id)
SELECT id,tenant_id,right(user_ref,2)::bigint
FROM mp_auth.mp_user WHERE user_ref LIKE 'user_group_history_%';

INSERT INTO ab_im.chat_participants (tenant_id,app_id,chat_id,user_id,role)
SELECT '11111111-1111-4111-8111-111111111111',901,9007199254740999,user_id,
       CASE WHEN user_id=41 THEN 'creator' ELSE 'member' END
FROM generate_series(41,44) AS user_id;

INSERT INTO ab_im.group_member_period
    (tenant_id,app_id,peer_type,peer_id,user_id,joined_pts,left_pts,state)
SELECT '11111111-1111-4111-8111-111111111111',901,'chat',9007199254740999,
       user_id,joined_pts,left_pts,state
FROM (VALUES
    (41,0::bigint,NULL::bigint,'joined'),
    (42,9007199254741000,9007199254741003,'left'),
    (42,9007199254741005,NULL,'joined'),
    (43,9007199254741008,NULL,'joined'),
    (44,0,NULL,'joined')
) AS period(user_id,joined_pts,left_pts,state);

INSERT INTO ab_im.im_messages
    (tenant_id,app_id,conversation_id,conv_seq,sender_user_id,random_id,date,envelope,group_pts)
SELECT '11111111-1111-4111-8111-111111111111',901,'chat:9007199254740999',
       sequence,41,sequence+10,now(),decode('03','hex'),group_pts
FROM (VALUES (3,9007199254741004),(4,9007199254741005),(5,9007199254741007),
             (6,9007199254741008)) AS message(sequence,group_pts);

UPDATE ab_im.im_conversations SET next_conv_seq=7,top_conv_seq=6
WHERE app_id=901 AND conversation_id='chat:9007199254740999';
UPDATE ab_im.chats SET pts=9007199254741008 WHERE app_id=901 AND id=9007199254740999;

SET LOCAL ROLE ab_im_app;
SELECT set_config('ab.tenant_id','11111111-1111-4111-8111-111111111111',true);

DO $$
DECLARE
    tenant CONSTANT uuid := '11111111-1111-4111-8111-111111111111';
    group_id CONSTANT bigint := 9007199254740999;
    sequences bigint[];
    head bigint;
BEGIN
    SELECT array_agg(conv_seq ORDER BY conv_seq DESC), max(top_conv_seq) INTO sequences,head
    FROM pg_temp.read_group_page(tenant,901,42,group_id,9223372036854775807,50,0,0);
    IF sequences IS DISTINCT FROM ARRAY[6,5,2]::bigint[] OR head IS DISTINCT FROM 6 THEN
        RAISE EXCEPTION 'rejoined member must see the old and new membership intervals, got % / %', sequences, head;
    END IF;
    SELECT array_agg(conv_seq ORDER BY conv_seq DESC) INTO sequences
    FROM pg_temp.read_group_page(tenant,901,42,group_id,4,2,4,1);
    IF sequences IS DISTINCT FROM ARRAY[5,2]::bigint[] THEN
        RAISE EXCEPTION 'nearest windows must filter hidden messages before applying limits, got %', sequences;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_temp.read_group_page(tenant,901,43,group_id,9223372036854775807,50,0,0)
                   WHERE top_conv_seq=0 AND conv_seq=0) THEN
        RAISE EXCEPTION 'current member without visible messages must receive an empty page with no hidden head';
    END IF;
    IF EXISTS (SELECT 1 FROM pg_temp.read_group_page(tenant,901,44,group_id,9223372036854775807,50,0,0))
        OR EXISTS (SELECT 1 FROM pg_temp.read_group_page(tenant,901,45,group_id,9223372036854775807,50,0,0))
        OR EXISTS (SELECT 1 FROM pg_temp.read_group_page(tenant,902,42,group_id,9223372036854775807,50,0,0)) THEN
        RAISE EXCEPTION 'inactive account, non-member and foreign app must all be denied';
    END IF;
END;
$$;

-- Keep the old roster row to exercise the active-interval check independently of roster deletion.
UPDATE ab_im.group_member_period SET state='left',left_pts=9007199254741008
WHERE app_id=901 AND peer_id=9007199254740999 AND user_id=42 AND state='joined';

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM pg_temp.read_group_page(
            '11111111-1111-4111-8111-111111111111',901,42,9007199254740999,9223372036854775807,50,0,0)
    ) THEN
        RAISE EXCEPTION 'removed member must lose access even while history and stale roster data remain';
    END IF;
END;
$$;
ROLLBACK;
