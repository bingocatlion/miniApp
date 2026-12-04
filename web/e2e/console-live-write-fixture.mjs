import assert from 'node:assert/strict';

const ids = {
  app: '018f0000-0000-7000-8000-000000007101',
  package: '018f0000-0000-7000-8000-000000007102',
  version: '018f0000-0000-7000-8000-000000007103',
  review: '018f0000-0000-7000-8000-000000007104'
};
const approver = 'console-demo-second-ops';

/** Builds the canonical app reference for this fixed fixture UUID. */
function appReference(id) {
  const alphabet = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
  let value = BigInt('0x' + id.replaceAll('-', ''));
  let digits = '';
  for (let index = 0; index < 26; index++) {
    digits = alphabet[Number(value & 31n)] + digits;
    value >>= 5n;
  }
  return 'mp_app_' + digits;
}

/** Adds write targets and a second operator to the locally seeded console demo. */
export async function seedConsoleWriteFixture(sql, receipt) {
  const { developer_login: developer, tenant_login: reviewer, operations_login: requester } = receipt;
  assert.match(developer, /^[a-z0-9@.-]+$/);
  assert.match(reviewer, /^[a-z0-9-]+$/);
  assert.match(requester, /^[a-z0-9-]+$/);
  const app = appReference(ids.app);
  await sql(`
    WITH actor AS (SELECT * FROM public.users WHERE username = '${requester}' AND account_kind = 'operator'),
    added AS (
      INSERT INTO public.users(id,tenant_id,username,email,password_hash,account_kind)
      SELECT (SELECT max(id)+1 FROM public.users),tenant_id,'${approver}',
             '${approver}@fixture.invalid',password_hash,account_kind FROM actor
      RETURNING id
    )
    INSERT INTO public.casbin_rule(ptype,v0,v1,v2)
    SELECT 'g','u:'||id::text,'platform_admin','*' FROM added;
    UPDATE public.tenants SET revision=7 WHERE id=(SELECT tenant_id FROM public.users WHERE email='${developer}');
    INSERT INTO mp_miniapp.miniapp(id,tenant_id,org_id,app_id,name,revision)
    SELECT '${ids.app}',org.tenant_id,org.id,'${app}','Matrix original',4
      FROM mp_developer.developer_org org JOIN public.users u ON u.id=org.owner_user_id
     WHERE u.email='${developer}';
    INSERT INTO mp_miniapp.package_artifact
      (id,tenant_id,miniapp_id,storage_key,sha256,size_bytes,main_size_bytes,file_count,app_config,pages,uploaded_by)
    SELECT '${ids.package}',m.tenant_id,m.id,'fixture/package',decode(repeat('0a',32),'hex'),
           1,1,1,'{}',ARRAY['pages/index'],org.owner_user_id
      FROM mp_miniapp.miniapp m JOIN mp_developer.developer_org org ON org.id=m.org_id WHERE m.id='${ids.app}';
    INSERT INTO mp_miniapp.miniapp_version(id,tenant_id,miniapp_id,version_name,package_id,state,submitted_by)
    SELECT '${ids.version}',tenant_id,miniapp_id,'1.0.0',id,'tenant_review',uploaded_by
      FROM mp_miniapp.package_artifact WHERE id='${ids.package}';
    INSERT INTO mp_review.review(id,tenant_id,version_id,stage,state,claimed_by,claimed_at,checklist,due_at,revision)
    SELECT '${ids.review}',v.tenant_id,v.id,'tenant','claimed',u.id,now(),
           '{"__mode":"tenant_only","items":[{"key":"privacy_policy","required":true,"kind":"bool","value":null}]}',
           now()+interval '1 day',4
      FROM mp_miniapp.miniapp_version v JOIN public.users u ON u.tenant_id=v.tenant_id
     WHERE v.id='${ids.version}' AND u.username='${reviewer}';
  `);
  return { app, review: ids.review, tenant: receipt.tenant_ref, approver };
}

/** Reads the authoritative effects from the same disposable PostgreSQL database. */
export async function verifyConsoleWriteFixture(sql, fixture, surface, approval) {
  const first = '018f0000-0000-7000-8000-000000000001';
  const second = '018f0000-0000-7000-8000-000000000002';
  const third = '018f0000-0000-7000-8000-000000000003';
  assert.match(fixture.tenant, /^mp_tnt_[A-Z0-9]{26}$/);
  if (surface === 'ops') assert.match(approval, /^[0-9a-f-]{36}$/i);
  const operations = {
    dev: [
      `SELECT jsonb_build_object('revision',m.revision,'name',m.name,
           'audit',(SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=m.tenant_id AND request_id='${second}'),
           'receipts',(SELECT count(*) FROM mp_platform.idempotency_key WHERE tenant_id=m.tenant_id
                       AND surface='dev' AND request_id IN ('${first}','${second}') AND status_code=200))
         FROM mp_miniapp.miniapp m WHERE id='${ids.app}'`,
      { revision: 5, name: 'Matrix updated', audit: 1, receipts: 1 }
    ],
    tenant: [
      `SELECT jsonb_build_object('revision',r.revision,'state',r.state,'version_revision',v.revision,
           'audit',(SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=r.tenant_id AND request_id='${second}'),
           'receipts',(SELECT count(*) FROM mp_platform.idempotency_key WHERE tenant_id=r.tenant_id
                       AND surface='tenant' AND request_id IN ('${first}','${second}') AND status_code=200))
         FROM mp_review.review r JOIN mp_miniapp.miniapp_version v ON r.version_id=v.id WHERE r.id='${ids.review}'`,
      { revision: 5, state: 'approved', version_revision: 2, audit: 1, receipts: 1 }
    ],
    ops: [
      `SELECT jsonb_build_object('revision',t.revision,'state',t.state,
           'approval',(SELECT count(*) FROM mp_audit.approval WHERE tenant_id=t.id AND id='${approval}'
                       AND state='executed' AND requested_by <> approved_by),
           'all_approvals',(SELECT count(*) FROM mp_audit.approval WHERE tenant_id=t.id AND action='tenant.suspend'),
           'jobs',(SELECT count(*) FROM mp_auth.revocation_job WHERE tenant_id=t.id AND reason='tenant_suspended'),
           'request_audit',(SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=t.id AND request_id='${first}' AND action='approval.requested'),
           'execution_audit',(SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=t.id AND request_id='${third}' AND action='approval.executed'),
           'receipts',(SELECT jsonb_agg(status_code ORDER BY request_id) FROM mp_platform.idempotency_key WHERE tenant_id=t.id
                       AND surface='admin' AND request_id IN ('${first}','${second}','${third}')))
         FROM public.tenants t WHERE t.tenant_ref='${fixture.tenant}'`,
      { revision: 8, state: 'suspended', approval: 1, all_approvals: 1, jobs: 1, request_audit: 1, execution_audit: 1, receipts: [202, 200] }
    ]
  };
  const [statement, expected] = operations[surface];
  const { stdout } = await sql(statement);
  const row = stdout.split('\n').find(line => line.trim().startsWith('{'));
  assert.ok(row, 'Write fixture returned no row');
  assert.deepEqual(JSON.parse(row), expected);
}
