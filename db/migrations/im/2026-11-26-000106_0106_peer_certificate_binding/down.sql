DROP FUNCTION mp_im.peer_certificate_binding(uuid, bigint, bigint, bigint);
DO $$
BEGIN
  IF to_regrole('ab_im_app') IS NOT NULL THEN
    REVOKE EXECUTE ON FUNCTION mp_auth.device_certificate_public_keys(timestamptz,text),
      mp_auth.read_device_certificate_status(uuid,uuid,uuid,uuid,bytea,timestamptz,timestamptz)
      FROM ab_im_app;
    REVOKE USAGE ON SCHEMA mp_im, mp_auth FROM ab_im_app;
  END IF;
END $$;
