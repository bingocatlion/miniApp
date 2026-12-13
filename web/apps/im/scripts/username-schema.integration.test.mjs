import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { once } from 'node:events';
import { readdir, readFile } from 'node:fs/promises';
import { randomUUID } from 'node:crypto';
import { promisify } from 'node:util';
import { test } from 'node:test';

const run = promisify(execFile);
const migrations = new URL('../../../../db/migrations/core/', import.meta.url);
const candidate = '2026-12-02-000057_0057_terminal_usernames';

/** Runs a migration contract only against the selected, labelled disposable loopback container. */
async function withSchema(action) {
  const container = process.env.MP_TEST_ENV_PG_CONTAINER ?? 'standalone-web-im-pg';
  const target = new URL(process.env.TEST_DATABASE_URL);
  assert.equal(target.hostname, '127.0.0.1');
  const { stdout } = await run('docker', ['inspect', '--format', '{{json .}}', container], { timeout: 5000 });
  const info = JSON.parse(stdout);
  assert.equal(info.Config.Labels['mp.test-env'], '1');
  assert.ok(info.NetworkSettings.Ports['5432/tcp'].some((port) => port.HostIp === '127.0.0.1' && port.HostPort === target.port));
  const database = `web_im_username_${randomUUID().replaceAll('-', '')}`;
  /** Sends SQL over stdin so no account data appears in command arguments. */
  const sql = async (db, statement) => {
    const child = spawn('docker', ['exec', '-i', container, 'psql', '-U', 'postgres', '-d', db, '-XAt', '-v', 'ON_ERROR_STOP=1'], { stdio: ['pipe', 'pipe', 'pipe'] });
    let output = '', error = '';
    child.stdout.on('data', (chunk) => { output += chunk; });
    child.stderr.on('data', (chunk) => { error += chunk; });
    child.stdin.end(statement);
    const [code] = await once(child, 'exit');
    assert.equal(code, 0, error);
    return output.trim();
  };
  try {
    await sql('postgres', `CREATE DATABASE ${database} OWNER mp_migrator;`);
    const baseline = (await readdir(migrations)).filter((name) => name < candidate).sort();
    const files = await Promise.all(baseline.map((name) => readFile(new URL(`${name}/up.sql`, migrations), 'utf8')));
    await sql(database, `SET ROLE mp_migrator;\n${files.map((file) => `BEGIN;\n${file}\nCOMMIT;`).join('\n')}`);
    await action((statement) => sql(database, statement));
  } finally { await sql('postgres', `DROP DATABASE IF EXISTS ${database} WITH (FORCE);`); }
}

test('should_assign_unique_sixteen_character_alphanumeric_usernames_to_existing_and_new_terminal_users', { timeout: 60_000 }, async () => {
  await withSchema(async (sql) => {
    // given: one account predating the migration; login identifiers remain independent.
    await sql(`INSERT INTO public.tenants(id,name,domain) VALUES ('11111111-1111-4111-8111-111111111111','Username fixture','username.example.test');
      INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source,login_id,login_id_kind,nickname)
      VALUES ('22222222-2222-4222-8222-222222222222','11111111-1111-4111-8111-111111111111','user_existing_fixture','native','old@example.test','email','Old user');`);
    // when: apply the candidate migration and register new accounts using the existing insert contract.
    await sql(`SET ROLE mp_migrator; BEGIN;\n${await readFile(new URL(`${candidate}/up.sql`, migrations), 'utf8')}\nCOMMIT;`);
    await sql(`INSERT INTO mp_auth.mp_user(tenant_id,user_ref,source,login_id,login_id_kind)
      SELECT '11111111-1111-4111-8111-111111111111','user_fixture_'||n,'native','user'||n||'@example.test','email' FROM generate_series(1,200) n;`);
    // then: persisted public names are unique and contain both letters and digits.
    const rows = JSON.parse(await sql(`SELECT json_agg(json_build_object('username',username,'login_id',login_id) ORDER BY login_id) FROM mp_auth.mp_user;`));
    assert.equal(rows.length, 201);
    for (const row of rows) assert.match(row.username, /^(?=.*[a-z])(?=.*[0-9])[a-z0-9]{16}$/);
    assert.equal(new Set(rows.map((row) => row.username)).size, 201);
    const old = rows.find((row) => row.login_id === 'old@example.test');
    await sql(`UPDATE mp_auth.mp_user SET nickname='Updated display name', revision=revision+1 WHERE id='22222222-2222-4222-8222-222222222222';`);
    assert.equal(await sql(`SELECT username FROM mp_auth.mp_user WHERE id='22222222-2222-4222-8222-222222222222';`), old.username);
  });
});

test('should_discover_only_active_users_visible_to_the_authenticated_im_application', { timeout: 60_000 }, async () => {
  await withSchema(async (sql) => {
    // given: registered accounts in two hosts and tenants, including an unavailable account.
    await sql(`SET ROLE mp_migrator; BEGIN;\n${await readFile(new URL(`${candidate}/up.sql`, migrations), 'utf8')}\nCOMMIT;`);
    const later = (await readdir(migrations)).filter((name) => name > candidate).sort();
    for (const name of later) await sql(`SET ROLE mp_migrator; BEGIN;\n${await readFile(new URL(`${name}/up.sql`, migrations), 'utf8')}\nCOMMIT;`);
    const im = new URL('../../../../db/migrations/im/', import.meta.url);
    const names = (await readdir(im)).sort();
    await sql(`SET ROLE mp_migrator;\n${(await Promise.all(names.map(async (name) => `BEGIN;\n${await readFile(new URL(`${name}/up.sql`, im), 'utf8')}\nCOMMIT;`))).join('\n')}`);
    await sql(`INSERT INTO public.tenants(id,name,domain) VALUES
      ('11111111-1111-4111-8111-111111111111','One','one.example.test'),
      ('22222222-2222-4222-8222-222222222222','Two','two.example.test');
      INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms) VALUES
      ('33333333-3333-4333-8333-333333333333','11111111-1111-4111-8111-111111111111','host_one','One',ARRAY['web']),
      ('44444444-4444-4444-8444-444444444444','11111111-1111-4111-8111-111111111111','host_other','Other',ARRAY['web']),
      ('55555555-5555-4555-8555-555555555555','22222222-2222-4222-8222-222222222222','host_two','Two',ARRAY['web']);
      INSERT INTO ab_im.tenant_app_id_mappings(tenant_id,app_id,ab_app_id,environment) VALUES
      ('11111111-1111-4111-8111-111111111111',901,'33333333-3333-4333-8333-333333333333','production'),
      ('11111111-1111-4111-8111-111111111111',902,'44444444-4444-4444-8444-444444444444','production'),
      ('22222222-2222-4222-8222-222222222222',903,'55555555-5555-4555-8555-555555555555','production');
      INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source,host_app_id,host_user_id,nickname,state)
      SELECT ('66666666-6666-4666-8666-'||lpad(n::text,12,'0'))::uuid,
        CASE WHEN n=4 THEN '22222222-2222-4222-8222-222222222222' ELSE '11111111-1111-4111-8111-111111111111' END::uuid,
        'user_discovery_'||n,'host',
        CASE WHEN n=4 THEN '55555555-5555-4555-8555-555555555555' WHEN n=3 THEN '44444444-4444-4444-8444-444444444444' ELSE '33333333-3333-4333-8333-333333333333' END::uuid,
        'host_subject_'||n,'Fixture Bob '||n,CASE WHEN n=2 THEN 'banned' ELSE 'active' END FROM generate_series(1,4) n;
      INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id) SELECT id,tenant_id,9007199254740992+right(user_ref,1)::bigint FROM mp_auth.mp_user;
      GRANT USAGE ON SCHEMA mp_im TO ab_im_app;
      GRANT EXECUTE ON FUNCTION mp_im.search_protocol_users(uuid,bigint,text,integer) TO ab_im_app;`);
    // when / then: the same authenticated tenant and app determine the full visible result set.
    const lookup = async (tenant, app, query) => JSON.parse((await sql(`SET ROLE ab_im_app; SELECT set_config('ab.tenant_id','${tenant}',false);
      SELECT coalesce(json_agg(json_build_object('id',im_user_id::text,'username',username,'name',nickname)),'[]') FROM mp_im.search_protocol_users('${tenant}',${app},'${query}',20);`)).split('\n').at(-1));
    const own = await lookup('11111111-1111-4111-8111-111111111111',901,'fixture');
    assert.equal(own.length,1);
    assert.equal(own[0].id,'9007199254740993');
    assert.equal(own[0].name,'Fixture Bob 1');
    assert.match(own[0].username,/^[a-z0-9]{16}$/);
    assert.deepEqual(await lookup('11111111-1111-4111-8111-111111111111',901,own[0].username.toUpperCase()),own);
    assert.deepEqual(await lookup('11111111-1111-4111-8111-111111111111',903,'fixture'),[]);
    assert.deepEqual(await lookup('22222222-2222-4222-8222-222222222222',903,'fixture'),[{ id:'9007199254740996',username:(await lookup('22222222-2222-4222-8222-222222222222',903,'fixture'))[0].username,name:'Fixture Bob 4' }]);
  });
});

test('should_reject_malformed_or_duplicate_public_usernames_at_the_database_boundary', { timeout: 60_000 }, async () => {
  await withSchema(async (sql) => {
    await sql(`SET ROLE mp_migrator; BEGIN;\n${await readFile(new URL(`${candidate}/up.sql`, migrations), 'utf8')}\nCOMMIT;`);
    await sql(`INSERT INTO public.tenants(id,name,domain) VALUES ('11111111-1111-4111-8111-111111111111','One','validation.example.test');`);
    // Existing constraints are the server boundary even for direct database writers.
    for (const name of ['short1', 'abcdefghijklmnop', '1234567890123456', 'ABCDEFGHIJKLMN12', 'abcdefghijklmn12x', 'abcdefghijklm_12']) {
      await assert.rejects(sql(`INSERT INTO mp_auth.mp_user(tenant_id,user_ref,source,username) VALUES ('11111111-1111-4111-8111-111111111111','user_bad_fixture','native','${name}');`), /terminal_username_format/);
    }
    await sql(`INSERT INTO mp_auth.mp_user(tenant_id,user_ref,source,username) VALUES ('11111111-1111-4111-8111-111111111111','user_one_fixture','native','abcdefghijklmn12');`);
    await assert.rejects(sql(`INSERT INTO mp_auth.mp_user(tenant_id,user_ref,source,username) VALUES ('11111111-1111-4111-8111-111111111111','user_two_fixture','native','abcdefghijklmn12');`), /terminal_username_unique/);
  });
});

test('should_preserve_native_membership_after_logout_without_granting_the_auth_role_direct_membership_writes', { timeout: 60_000 }, async () => {
  await withSchema(async (sql) => {
    await sql(`SET ROLE mp_migrator; BEGIN;\n${await readFile(new URL(`${candidate}/up.sql`, migrations), 'utf8')}\nCOMMIT;`);
    // Existing bindings predate the membership migration and must be backfilled.
    await sql(`INSERT INTO public.tenants(id,name,domain) VALUES ('11111111-1111-4111-8111-111111111111','One','membership.example.test');
      INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,user_source) VALUES ('33333333-3333-4333-8333-333333333333','11111111-1111-4111-8111-111111111111','host_membership','One',ARRAY['web'],'native');
      INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source) VALUES
      ('44444444-4444-4444-8444-444444444444','11111111-1111-4111-8111-111111111111','user_member_one','native'),
      ('55555555-5555-4555-8555-555555555555','11111111-1111-4111-8111-111111111111','user_member_two','native');
      INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,user_id) VALUES
      ('66666666-6666-4666-8666-666666666666','11111111-1111-4111-8111-111111111111','33333333-3333-4333-8333-333333333333',decode(repeat('11',32),'hex'),decode(repeat('22',32),'hex'),'44444444-4444-4444-8444-444444444444');`);
    const later = (await readdir(migrations)).filter((name) => name > candidate).sort();
    for (const name of later) await sql(`SET ROLE mp_migrator; BEGIN;\n${await readFile(new URL(`${name}/up.sql`, migrations), 'utf8')}\nCOMMIT;`);
    const roles = await readFile(new URL('../../../../db/roles.sql',import.meta.url),'utf8');
    const rls = await readFile(new URL('../../../../db/rls.sql',import.meta.url),'utf8');
    await sql(roles+'\n'+rls);
    assert.equal(await sql(`SELECT count(*) FROM mp_auth.native_user_host;`),'1');
    // A normal low-privilege Auth device transition captures another native member atomically.
    await sql(`SET ROLE mp_auth_app; SELECT set_config('ab.tenant_id','11111111-1111-4111-8111-111111111111',false);
      UPDATE mp_auth.device_key SET user_id=NULL WHERE id='66666666-6666-4666-8666-666666666666';
      UPDATE mp_auth.device_key SET user_id='55555555-5555-4555-8555-555555555555' WHERE id='66666666-6666-4666-8666-666666666666';
      UPDATE mp_auth.device_key SET user_id=NULL WHERE id='66666666-6666-4666-8666-666666666666';`);
    assert.equal(await sql(`SELECT count(*) FROM mp_auth.native_user_host;`),'2');
    assert.equal(await sql(`SELECT has_table_privilege('mp_auth_app','mp_auth.native_user_host','INSERT');`),'f');
    assert.equal(await sql(`SELECT relrowsecurity FROM pg_class WHERE oid='mp_auth.native_user_host'::regclass;`),'t');
  });
});

test('should_backfill_twenty_thousand_existing_users_in_one_atomic_migration_without_exhausting_shared_locks', { timeout: 60_000 }, async () => {
  await withSchema(async (sql) => {
    await sql(`INSERT INTO public.tenants(id,name,domain) VALUES ('11111111-1111-4111-8111-111111111111','Large fixture','large.example.test');
      INSERT INTO mp_auth.mp_user(tenant_id,user_ref,source) SELECT '11111111-1111-4111-8111-111111111111','large_user_'||n,'native' FROM generate_series(1,20000) n;`);
    // Production migration files run atomically while ALTER TABLE retains its exclusive table lock.
    await sql(`SET ROLE mp_migrator; BEGIN;\n${await readFile(new URL(`${candidate}/up.sql`,migrations),'utf8')}\nCOMMIT;`);
    assert.equal(await sql(`SELECT count(*) FROM mp_auth.mp_user WHERE username ~ '^[a-z0-9]{16}$';`),'20000');
    assert.equal(await sql(`SELECT count(DISTINCT username) FROM mp_auth.mp_user;`),'20000');
  });
});
