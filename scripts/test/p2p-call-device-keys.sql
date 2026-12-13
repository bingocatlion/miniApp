-- Run as the owner of a scratch database after core and IM migrations, roles.sql and rls.sql.
\set ON_ERROR_STOP on
BEGIN;
INSERT INTO public.tenants(id,name,domain)
  VALUES ('00000000-0000-0000-0000-000000008001','Call key fixture','call-key-fixture.example');
INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,user_source)
  VALUES ('00000000-0000-0000-0000-000000008002','00000000-0000-0000-0000-000000008001',
    'call-key-fixture','Call key fixture',ARRAY['web'],'native');
INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source)
  VALUES ('00000000-0000-0000-0000-000000008003','00000000-0000-0000-0000-000000008001','mp_usr_00000000000000000000010003','native');
INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,user_id)
  VALUES ('00000000-0000-0000-0000-000000008004','00000000-0000-0000-0000-000000008001','00000000-0000-0000-0000-000000008002',
    decode(repeat('81',32),'hex'),decode(repeat('82',32),'hex'),'00000000-0000-0000-0000-000000008003');
INSERT INTO ab_im.tenant_app_id_mappings(tenant_id,app_id,ab_app_id,environment)
  VALUES ('00000000-0000-0000-0000-000000008001',80401,'00000000-0000-0000-0000-000000008002','production');
INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id)
  VALUES ('00000000-0000-0000-0000-000000008003','00000000-0000-0000-0000-000000008001',80501);
INSERT INTO ab_im.device_ids(device_id,created_at,updated_at,device_key_id)
  VALUES (80601,0,0,'00000000-0000-0000-0000-000000008004');

SET LOCAL ROLE ab_im_app;
SET LOCAL ab.tenant_id = '00000000-0000-0000-0000-000000008001';
DO $test$
DECLARE
  tenant constant uuid := '00000000-0000-0000-0000-000000008001';
  device constant uuid := '00000000-0000-0000-0000-000000008004';
  now_at constant timestamptz := to_timestamp(1000);
  one constant bytea := decode(repeat('01',32),'hex');
  two constant bytea := decode(repeat('02',32),'hex');
  sig constant bytea := decode(repeat('03',64),'hex');
BEGIN
  IF mp_im.read_own_call_key_revision(tenant,80401,80501,80601) IS DISTINCT FROM 0 THEN
    RAISE EXCEPTION 'an enrolled device with no keys must start at revision zero';
  END IF;
  IF mp_im.publish_call_device_key(tenant,80401,80501,80601,device,1,1100,one,sig,'fixture-cert',now_at) <> 'published' THEN
    RAISE EXCEPTION 'first signed key was not stored';
  END IF;
  IF mp_im.publish_call_device_key(tenant,80401,80501,80601,device,1,1100,one,sig,'fixture-cert',now_at) <> 'replayed'
     OR mp_im.publish_call_device_key(tenant,80401,80501,80601,device,1,1100,two,sig,'fixture-cert',now_at) <> 'conflict'
     OR mp_im.publish_call_device_key(tenant,80401,80501,80601,device,3,1150,two,sig,'fixture-cert',now_at) <> 'conflict' THEN
    RAISE EXCEPTION 'a replay, conflicting rewrite or skipped revision had an incorrect result';
  END IF;
  IF mp_im.publish_call_device_key(tenant,80401,80501,80601,device,2,1050,two,sig,'fixture-cert',now_at) <> 'published'
     OR mp_im.publish_call_device_key(tenant,80401,80501,80601,device,1,1100,one,sig,'fixture-cert',now_at) <> 'conflict' THEN
    RAISE EXCEPTION 'rotation failed or allowed restoring a superseded key';
  END IF;
  IF (SELECT public_key FROM mp_im.read_call_device_key(tenant,80401,80501,80601,NULL,now_at)) IS DISTINCT FROM two
     OR (SELECT public_key FROM mp_im.read_call_device_key(tenant,80401,80501,80601,1,now_at)) IS DISTINCT FROM one
     OR (SELECT certificate FROM mp_im.read_call_device_key(tenant,80401,80501,80601,1,now_at)) IS DISTINCT FROM 'fixture-cert' THEN
    RAISE EXCEPTION 'the current key or exact historical revision is incorrect without a peer lease';
  END IF;
  IF EXISTS (SELECT FROM mp_im.read_call_device_key(tenant,80401,80501,80601,NULL,to_timestamp(1050)))
     OR NOT EXISTS (SELECT FROM mp_im.read_call_device_key(tenant,80401,80501,80601,1,to_timestamp(1050))) THEN
    RAISE EXCEPTION 'expired current key fell back to an older revision or blocked an exact live historical read';
  END IF;
  IF mp_im.read_own_call_key_revision(tenant,80401,80501,80601) IS DISTINCT FROM 2 THEN
    RAISE EXCEPTION 'expiry or superseded history lost the latest revision';
  END IF;
  IF mp_im.publish_call_device_key(tenant,80401,80501,80601,device,3,1000,two,sig,'fixture-cert',now_at) <> 'denied'
     OR mp_im.publish_call_device_key(tenant,80401,80501,80601,tenant,3,1200,two,sig,'fixture-cert',now_at) <> 'denied'
     OR EXISTS (SELECT FROM mp_im.read_call_device_key(tenant,80402,80501,80601,NULL,now_at))
     OR EXISTS (SELECT FROM mp_im.read_call_device_key(tenant,80401,80502,80601,NULL,now_at)) THEN
    RAISE EXCEPTION 'an expired proof, different Auth device or out-of-scope read was accepted';
  END IF;
  PERFORM set_config('ab.tenant_id', '00000000-0000-0000-0000-000000008009', true);
  IF EXISTS (SELECT FROM mp_im.read_call_device_key(tenant,80401,80501,80601,1,now_at))
     OR mp_im.read_own_call_key_revision(tenant,80401,80501,80601) IS NOT NULL
     OR has_table_privilege(current_user, 'ab_im.p2p_call_device_keys', 'SELECT')
     OR has_table_privilege(current_user, 'ab_im.p2p_call_device_keys', 'INSERT')
     OR mp_im.publish_call_device_key(tenant,80401,80501,80601,device,3,1200,two,sig,'fixture-cert',now_at) <> 'denied' THEN
    RAISE EXCEPTION 'another tenant could access call keys';
  END IF;
END $test$;

RESET ROLE;
UPDATE mp_auth.device_key SET state='revoked' WHERE id='00000000-0000-0000-0000-000000008004';
SET LOCAL ROLE ab_im_app;
SET LOCAL ab.tenant_id = '00000000-0000-0000-0000-000000008001';
DO $test$
DECLARE
  tenant constant uuid := '00000000-0000-0000-0000-000000008001';
  device constant uuid := '00000000-0000-0000-0000-000000008004';
BEGIN
  IF EXISTS (SELECT FROM mp_im.read_call_device_key(tenant,80401,80501,80601,1,to_timestamp(1000)))
     OR mp_im.read_own_call_key_revision(tenant,80401,80501,80601) IS NOT NULL
     OR mp_im.publish_call_device_key(tenant,80401,80501,80601,device,3,1200,
         decode(repeat('09',32),'hex'),decode(repeat('09',64),'hex'),'fixture-cert',to_timestamp(1000)) <> 'denied' THEN
    RAISE EXCEPTION 'revoked device could use the key directory';
  END IF;
END $test$;
ROLLBACK;
SELECT 'call device key storage contract passed';
