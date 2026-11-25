-- Protocol app 1 is the legacy default. Continue above any existing bindings.
CREATE SEQUENCE ab_im.host_app_protocol_id_seq AS bigint MINVALUE 1 NO CYCLE;
SELECT setval(
  'ab_im.host_app_protocol_id_seq',
  greatest(coalesce(max(app_id), 1), 1),
  true
)
FROM ab_im.tenant_app_id_mappings;
