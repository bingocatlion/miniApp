\set ON_ERROR_STOP on
INSERT INTO public.tenants(id, name, domain) VALUES
  ('11111111-1111-4111-8111-111111111111','Group period fixture','periods.example.test'),
  ('22222222-2222-4222-8222-222222222222','Other tenant fixture','other-periods.example.test');

INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
  VALUES ('33333333-3333-4333-8333-333333333333','11111111-1111-4111-8111-111111111111',
  'host_period_fixture','Group period fixture',ARRAY['web']);

INSERT INTO ab_im.tenant_app_id_mappings(tenant_id,app_id,ab_app_id,environment)
  VALUES ('11111111-1111-4111-8111-111111111111',901,'33333333-3333-4333-8333-333333333333','production');

-- This row predates 0142. The same message boundary closes and later reopens.
INSERT INTO ab_im.group_member_period(tenant_id,app_id,peer_type,peer_id,user_id,joined_pts,left_pts,state)
  VALUES ('11111111-1111-4111-8111-111111111111',901,'chat',17,9007199254740993,0,0,'left');
