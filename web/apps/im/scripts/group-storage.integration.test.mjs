import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { once } from 'node:events';
import { randomUUID } from 'node:crypto';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { validateLocalPostgres } from './local-dependencies.mjs';
import { withLocalMinioBucket } from './local-minio-fixture.mjs';
import { inspectLocalEnvironment, LocalStorageError, recheckLocalStorage, watchLocalStorage } from './preflight.mjs';

const run = promisify(execFile);
const root = fileURLToPath(new URL('../../../..', import.meta.url));

/** Sends fixture SQL over stdin without exposing passwords or metadata in process arguments. */
async function sql(container, database, statement) {
  const child = spawn('docker',['exec','-i',container,'psql','-U','postgres','-d',database,'-XAt','-v','ON_ERROR_STOP=1'],{stdio:['pipe','pipe','pipe']});
  let output='',error='';
  child.stdout.on('data',(chunk)=>{output+=chunk;});
  child.stderr.on('data',(chunk)=>{error+=chunk;});
  child.stdin.end(statement);
  const [code]=await once(child,'exit');
  assert.equal(code,0,error);
  return output.trim();
}

/** Applies the same isolated PostgreSQL, Redis and Rust contract fixture to one test run. */
async function runContract(args = [], extraEnvironment = {}) {
  const preflight=await inspectLocalEnvironment({requireLocalSocket:true});
  if (!preflight.ok) throw new LocalStorageError(preflight);
  const container=process.env.MP_TEST_ENV_PG_CONTAINER??'standalone-web-im-pg';
  const {stdout}=await run('docker',['inspect','--format','{{json .}}',container],{timeout:5000});
  const admin=validateLocalPostgres(process.env.TEST_DATABASE_URL,JSON.parse(stdout));
  const redisContainer=process.env.MP_TEST_ENV_REDIS_CONTAINER??'standalone-web-im-redis';
  const redisTarget=new URL(process.env.MP_TEST_REDIS_URL??'redis://127.0.0.1:65407/');
  const redisInfo=JSON.parse((await run('docker',['inspect','--format','{{json .}}',redisContainer],{timeout:5000})).stdout);
  const redisPorts=redisInfo?.NetworkSettings?.Ports?.['6379/tcp']??[];
  assert.equal(redisTarget.protocol,'redis:','group relay fixture requires local Redis');
  assert.equal(redisTarget.hostname,'127.0.0.1','group relay fixture requires loopback Redis');
  assert.equal(redisInfo?.Config?.Labels?.['mp.test-env'],'1','group relay fixture requires labelled Redis');
  assert.ok(redisPorts.length && redisPorts.every((binding)=>binding.HostIp==='127.0.0.1'),'Redis must publish only on loopback');
  assert.ok(redisPorts.some((binding)=>binding.HostPort===(redisTarget.port||'6379')),'Redis URL must match the selected disposable container');
  const database=`web_im_group_${randomUUID().replaceAll('-','')}`;
  assert.ok(process.env.IM_GROUP_CONTRACT_BIN,'explicit compiled group contract executable required');
  const available=await recheckLocalStorage(preflight);
  if (!available.ok) throw new LocalStorageError(available);
  const storage=new AbortController();
  const {signal}=storage;
  const stopMonitoring=watchLocalStorage(preflight,(report)=>storage.abort(new LocalStorageError(report)));
  try {
    await sql(container,'postgres',`CREATE DATABASE ${database} OWNER mp_migrator;`);
    signal.throwIfAborted();
    admin.pathname=`/${database}`;
    await run(process.env.IM_LOCAL_MIGRATE_BIN,['up','--set','core,im'],{cwd:root,env:{MP_MIGRATE_URL:admin.href},timeout:30_000,maxBuffer:2*1024*1024,signal});
    signal.throwIfAborted();
    await sql(container,database,`INSERT INTO public.tenants(id,name,domain) VALUES
      ('11111111-1111-4111-8111-111111111111','Group fixture one','group-one.example.test'),
      ('22222222-2222-4222-8222-222222222222','Group fixture two','group-two.example.test');
      INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms) VALUES
      ('33333333-3333-4333-8333-333333333333','11111111-1111-4111-8111-111111111111','host_group_one','One',ARRAY['web']),
      ('44444444-4444-4444-8444-444444444444','11111111-1111-4111-8111-111111111111','host_group_other','Other',ARRAY['web']),
      ('55555555-5555-4555-8555-555555555555','22222222-2222-4222-8222-222222222222','host_group_two','Two',ARRAY['web']);
      INSERT INTO ab_im.tenant_app_id_mappings(tenant_id,app_id,ab_app_id,environment) VALUES
      ('11111111-1111-4111-8111-111111111111',901,'33333333-3333-4333-8333-333333333333','production'),
      ('11111111-1111-4111-8111-111111111111',902,'44444444-4444-4444-8444-444444444444','production'),
      ('22222222-2222-4222-8222-222222222222',903,'55555555-5555-4555-8555-555555555555','production');
      INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source,host_app_id,host_user_id,nickname,state)
      SELECT ('66666666-6666-4666-8666-'||lpad(n::text,12,'0'))::uuid,
        CASE WHEN n=5 THEN '22222222-2222-4222-8222-222222222222' ELSE '11111111-1111-4111-8111-111111111111' END::uuid,
        'user_group_'||n,'host',
        CASE WHEN n=5 THEN '55555555-5555-4555-8555-555555555555' WHEN n=4 THEN '44444444-4444-4444-8444-444444444444' ELSE '33333333-3333-4333-8333-333333333333' END::uuid,
        'group_subject_'||n,'Group User '||n,CASE WHEN n=6 THEN 'banned' ELSE 'active' END
      FROM generate_series(1,6) n;
      INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id) SELECT id,tenant_id,9007199254740992+right(user_ref,1)::bigint FROM mp_auth.mp_user;`);
    signal.throwIfAborted();
    const result=await run(process.env.IM_GROUP_CONTRACT_BIN,['--test-threads=1','--nocapture', ...args],{
      cwd:root,env:{...process.env,...extraEnvironment,MP_TEST_GROUP_DATABASE_URL:admin.href,MP_TEST_GROUP_REDIS_URL:redisTarget.href},timeout:90_000,maxBuffer:1024*1024,signal,
    });
    signal.throwIfAborted();
    process.stdout.write(result.stdout);
    return result.stdout;
  } catch (error) {
    signal.throwIfAborted();
    throw error;
  } finally {
    stopMonitoring();
    await sql(container,'postgres',`DROP DATABASE IF EXISTS ${database} WITH (FORCE);`);
  }
}

test('should_enforce_atomic_group_storage_under_the_real_restricted_postgres_role', {timeout:120_000}, () => runContract());

if (process.env.IM_ATTACHMENT_S3_CONTRACT === '1') {
  test('should_transfer_and_reclaim_attachments_using_real_loopback_object_storage', {timeout:120_000}, () =>
    withLocalMinioBucket(async (environment, { listKeys, listUploads }) => {
      const output = await runContract([
        '--ignored', '--exact', 'rpc_contract::attachment::should_transfer_verified_object_bytes_through_shared_attachment_rpcs',
      ], environment);
      const retained = output.match(/retained attachment IDs: ([0-9a-f-]{36}) ([0-9a-f-]{36}) ([0-9a-f-]{36})/);
      assert.ok(retained, 'the contract must report the three retained object IDs');
      const multipart = output.match(/committed multipart attachment ID: ([0-9a-f-]{36})/);
      assert.ok(multipart, 'the contract must report the committed multipart object');
      const direct = output.match(/committed direct attachment ID: ([0-9a-f-]{36})/);
      assert.ok(direct, 'the contract must report the committed direct object');
      const directMultipart = output.match(/committed direct multipart attachment ID: ([0-9a-f-]{36})/);
      assert.ok(directMultipart, 'the contract must report the committed direct multipart object');
      const prefix = 'im-attachments/11111111-1111-4111-8111-111111111111/901';
      const expected = [...retained.slice(1), multipart[1], direct[1], directMultipart[1]].map((id) => `${prefix}/${id}`);
      assert.deepEqual((await listKeys()).sort(), expected.sort());
      assert.deepEqual(await listUploads(), [], 'MinIO must have no unfinished parts in the fixture');
    }));
}
