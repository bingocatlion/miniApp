LOCK TABLE ab_im.chat_participants IN ACCESS EXCLUSIVE MODE;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM ab_im.chat_participants WHERE pinned_order IS NOT NULL) THEN
        RAISE EXCEPTION 'cannot roll back basic group pins while a membership is pinned';
    END IF;
END;
$$;

DROP INDEX ab_im.uq_chat_participants_owner_pinned_order;

ALTER TABLE ab_im.chat_participants DROP COLUMN pinned_order;
