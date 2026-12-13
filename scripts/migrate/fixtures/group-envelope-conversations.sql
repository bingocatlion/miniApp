\set ON_ERROR_STOP on
BEGIN;
SET LOCAL ROLE ab_im_app;
SELECT set_config('ab.tenant_id', '11111111-1111-4111-8111-111111111111', true);

-- Populate the same physical row on either schema so the baseline exercises its actual constraints.
INSERT INTO ab_im.im_conversations
SELECT row.*
  FROM jsonb_populate_record(NULL::ab_im.im_conversations, jsonb_build_object(
      'tenant_id', '11111111-1111-4111-8111-111111111111', 'app_id', 901,
      'conversation_id', 'chat:9007199254740999', 'kind', 2, 'chat_id', 9007199254740999,
      'user_lo', 0, 'user_hi', 0, 'policy', 1, 'next_conv_seq', 3, 'top_conv_seq', 2,
      'created_at', now(), 'push_ref', '77777777-7777-4777-8777-777777777777'
  )) AS row;

INSERT INTO ab_im.im_messages
    (tenant_id, app_id, conversation_id, conv_seq, sender_user_id, random_id, date, envelope, group_pts)
VALUES
    ('11111111-1111-4111-8111-111111111111', 901, 'chat:9007199254740999', 1, 41, 11, now(), decode('01','hex'), 9007199254741000),
    ('11111111-1111-4111-8111-111111111111', 901, 'chat:9007199254740999', 2, 41, 12, now(), decode('02','hex'), 9007199254741003);

DO $$
DECLARE
    tenant CONSTANT uuid := '11111111-1111-4111-8111-111111111111';
    group_id CONSTANT bigint := 9007199254740999;
BEGIN
    IF (SELECT array_agg(group_pts ORDER BY conv_seq) FROM ab_im.im_messages
        WHERE app_id=901 AND conversation_id='chat:9007199254740999')
        IS DISTINCT FROM ARRAY[9007199254741000,9007199254741003]::bigint[] THEN
        RAISE EXCEPTION 'group PTS must round-trip independently of the conversation sequence';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM ab_im.im_messages WHERE app_id=901 AND conversation_id='dm:41:42'
                   AND conv_seq=1 AND envelope=decode('44','hex') AND group_pts IS NULL) THEN
        RAISE EXCEPTION 'existing private envelope must be preserved';
    END IF;
    BEGIN
        INSERT INTO ab_im.im_conversations (tenant_id,app_id,conversation_id,kind,chat_id,user_lo,user_hi)
        VALUES (tenant,902,'chat:9007199254740999',2,group_id,0,0);
        RAISE EXCEPTION 'group references must remain scoped to their original app';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO ab_im.im_conversations (tenant_id,app_id,conversation_id,kind,chat_id,user_lo,user_hi)
        VALUES (tenant,901,'chat:17',2,group_id,0,0);
        RAISE EXCEPTION 'group references must use the canonical keyed ID';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        UPDATE ab_im.im_conversations SET policy=2 WHERE app_id=901 AND conversation_id='chat:9007199254740999';
        RAISE EXCEPTION 'basic group history storage admits PLAIN conversations only';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO ab_im.im_conversations (tenant_id,app_id,conversation_id,kind,chat_id,user_lo,user_hi)
        VALUES (tenant,901,'chat:9007199254741000',2,NULL,0,0);
        RAISE EXCEPTION 'a group conversation must have an actual chat ID';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO ab_im.im_conversations (tenant_id,app_id,conversation_id,kind,chat_id,user_lo,user_hi)
        VALUES (tenant,901,'dm:41:43',1,group_id,41,43);
        RAISE EXCEPTION 'a private conversation cannot carry a chat ID';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO ab_im.im_messages (tenant_id,app_id,conversation_id,conv_seq,sender_user_id,random_id,date,envelope)
        VALUES (tenant,901,'chat:9007199254740999',3,41,13,now(),decode('03','hex'));
        RAISE EXCEPTION 'a group message must carry its membership-visible position';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO ab_im.im_messages (tenant_id,app_id,conversation_id,conv_seq,sender_user_id,random_id,date,envelope,group_pts)
        VALUES (tenant,901,'chat:9007199254740999',3,41,13,now(),decode('03','hex'),9007199254741003);
        RAISE EXCEPTION 'a group position must identify at most one canonical message';
    EXCEPTION WHEN unique_violation THEN NULL;
    END;
    BEGIN
        UPDATE ab_im.im_messages SET group_pts=1 WHERE app_id=901 AND conversation_id='dm:41:42';
        RAISE EXCEPTION 'a private message cannot carry a group position';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
END;
$$;
COMMIT;
