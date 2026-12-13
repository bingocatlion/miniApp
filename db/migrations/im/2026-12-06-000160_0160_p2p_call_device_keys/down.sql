-- Dropping a published revision would erase the protection against rollback to an old key.
DO $$
BEGIN
    IF EXISTS (SELECT FROM ab_im.p2p_call_device_keys) THEN
        RAISE EXCEPTION 'cannot remove call device key revisions that have been published';
    END IF;
END;
$$;
DROP FUNCTION mp_im.read_call_device_key(uuid,bigint,bigint,bigint,bigint,timestamptz);
DROP FUNCTION mp_im.publish_call_device_key(uuid,bigint,bigint,bigint,uuid,bigint,bigint,bytea,bytea,text,timestamptz);
DROP TABLE ab_im.p2p_call_device_keys;
