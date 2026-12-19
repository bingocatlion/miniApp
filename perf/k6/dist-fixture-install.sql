-- Preserve the original sample publication; synthesize the remaining metadata in bulk.
CREATE TEMP TABLE perf_template AS
SELECT p.* FROM mp_miniapp.package_artifact AS p
JOIN perf_app AS a ON a.id = p.miniapp_id WHERE NOT a.cloned;

INSERT INTO public.tenants(id, name, domain, tenant_ref)
SELECT id, 'Distribution performance fixture', domain, tenant_ref FROM perf_tenant WHERE cloned;

INSERT INTO public.users(id, tenant_id, username, email, password_hash)
SELECT owner, id, 'perf-owner', 'owner@' || domain, '!fixture' FROM perf_tenant WHERE cloned;

INSERT INTO mp_developer.developer_org(id, tenant_id, org_ref, name, owner_user_id, state)
SELECT org, id, org_ref, 'Performance fixture', owner, 'active' FROM perf_tenant WHERE cloned;

INSERT INTO mp_identity.host_app(id, tenant_id, host_ref, name, platforms)
SELECT host, id, host_ref, 'Performance fixture', ARRAY['android'] FROM perf_tenant WHERE cloned;

INSERT INTO mp_miniapp.miniapp(id, tenant_id, org_id, app_id, name, state, listing)
SELECT id, tenant, org, public_id, public_id, 'active', 'listed' FROM perf_app WHERE cloned;

INSERT INTO mp_miniapp.package_artifact(id, tenant_id, miniapp_id, storage_key, sha256, size_bytes,
                                     main_size_bytes, file_count, app_config, pages, uploaded_by)
SELECT a.artifact, a.tenant, a.id, format('packages/%s/%s/%s.zip', a.tenant, a.id, a.version),
       p.sha256, p.size_bytes, p.main_size_bytes, p.file_count, p.app_config, p.pages, a.owner
FROM perf_app a CROSS JOIN perf_template p WHERE a.cloned;

INSERT INTO mp_miniapp.miniapp_version(id, tenant_id, miniapp_id, version_name, package_id, state, submitted_by)
SELECT version, tenant, id, '1.0.66', artifact, 'dev', owner FROM perf_app WHERE cloned;

INSERT INTO mp_release.miniapp_host_binding(tenant_id, miniapp_id, host_app_id, state, decided_by, decided_at)
SELECT tenant, id, host, 'approved', owner, now() FROM perf_app WHERE cloned;

INSERT INTO mp_release.release(tenant_id, miniapp_id, version_id, slot, ratio, created_by)
SELECT tenant, id, version, 'stable', 100, owner FROM perf_app WHERE cloned;

UPDATE mp_miniapp.miniapp_version v SET state = 'online', approved_at = now()
FROM perf_app a WHERE a.cloned AND v.id = a.version;

INSERT INTO mp_auth.device_key(id, tenant_id, host_app_id, device_hash, public_key, platform)
SELECT id, tenant, host, decode(device_hash, 'hex'),
       decode('d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a', 'hex'), 'android'
FROM perf_device;

INSERT INTO mp_dist.manifest_token(token_hash, tenant_id, host_app_id, device_key_id, expires_at)
SELECT decode(token_hash, 'hex'), tenant, host, id, now() + interval '1 day'
FROM perf_device;
