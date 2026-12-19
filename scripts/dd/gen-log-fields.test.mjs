import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build, classify, walk } from './gen-log-fields.mjs';

test('secrets are redacted, refs and counts are not', () => {
  for (const n of ['password', 'access_token', 'refresh_token', 'client_secret', 'code_verifier', 'totp', 'sign', 'sign_key', 'sign_key_enc', 'mt']) {
    assert.equal(classify(n).class, 'D', n);
  }
  for (const n of ['token_ref', 'secret_hash', 'token_count', 'session_id']) {
    assert.notEqual(classify(n).class, 'D', n);
  }
});

test('person identifiers are hmac hashed', () => {
  for (const n of ['user_ref', 'tenant_ref', 'email', 'phone', 'ip', 'openid', 'device_id', 'host_user_id']) {
    assert.equal(classify(n).class, 'B', n);
  }
});

test('structured values are raw, free text is digested', () => {
  assert.equal(classify('count', 'integer').class, 'A');
  assert.equal(classify('created_at', 'timestamp').class, 'A');
  assert.equal(classify('state', 'string').class, 'A');
  assert.equal(classify('ratio').class, 'A');
  assert.equal(classify('kind', 'enum').class, 'A');
  assert.equal(classify('name', 'string').class, 'C');
  assert.equal(classify('note').class, 'C');
  assert.equal(classify('secret_hash').class, 'A');
});

test('walk visits nested properties, array items and unions with their kinds', () => {
  const seen = [];
  walk(
    {
      properties: {
        a: { type: 'integer' },
        b: { type: 'array', items: { properties: { c: { type: 'string', format: 'date-time' } } } },
        d: { oneOf: [{ properties: { e: { enum: ['x'] } } }] },
      },
    },
    (n, k) => seen.push(`${n}:${k}`),
  );
  assert.deepEqual(seen, ['a:integer', 'b:array', 'c:timestamp', 'd:null', 'e:enum']);
});

test('build lists every field once, sorted, with the contract hash', () => {
  const catalog = {
    contract_hash: 'h1',
    methods: [
      { request_schema: { properties: { password: { type: 'string' }, name: { type: 'string' } } }, response_schema: { 'x-loose': true } },
      { request_schema: { properties: { name: { type: 'string' } } }, response_schema: { properties: { user_ref: { type: 'string' } } } },
    ],
  };
  const out = JSON.parse(build(catalog));
  assert.equal(out.contract_hash, 'h1');
  assert.deepEqual(Object.keys(out.fields), ['name', 'password', 'user_ref']);
  assert.deepEqual(out.fields.password, { class: 'D', rule: 'name:secret' });
  assert.equal(out.fields.user_ref.class, 'B');
});

test('committed docs/contracts/log-fields.json matches the catalog', async () => {
  const { readFileSync } = await import('node:fs');
  const catalog = JSON.parse(readFileSync(new URL('../../docs/contracts/catalog.json', import.meta.url), 'utf8'));
  const committed = readFileSync(new URL('../../docs/contracts/log-fields.json', import.meta.url), 'utf8');
  assert.equal(committed, build(catalog), 'stale: run node scripts/dd/gen-log-fields.mjs');
});
