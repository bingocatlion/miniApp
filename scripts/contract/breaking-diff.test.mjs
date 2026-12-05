import { test } from 'node:test';
import assert from 'node:assert/strict';
import { breakingChanges } from './breaking-diff.mjs';

const obj = (props, required = Object.keys(props)) => ({ type: 'object', properties: props, required });
const S = { type: 'string' };
const method = (over = {}) => ({
  id: 'dev.apps.get', http: { method: 'GET', path: '/apps/{app}' },
  request_schema: null,
  response_schema: obj({ app_id: S, name: S, state: { type: 'string', enum: ['draft', 'active'] } }),
  ...over,
});
const doc = (...methods) => ({ methods });

test('should_fail_when_dev_apps_get_response_field_is_deleted', () => {
  const head = method({ response_schema: obj({ app_id: S, state: { type: 'string', enum: ['draft', 'active'] } }) });
  assert.deepEqual(breakingChanges(doc(method()), doc(head)), ['dev.apps.get.response.name: 删除字段']);
});

test('should_pass_when_an_optional_field_is_added', () => {
  const r = method().response_schema;
  const head = method({ response_schema: obj({ ...r.properties, icon_url: S }, r.required) });
  assert.deepEqual(breakingChanges(doc(method()), doc(head)), []);
});

test('should_fail_on_type_change_enum_removal_and_route_change', () => {
  const head = method({
    http: { method: 'GET', path: '/apps/{id}' },
    response_schema: obj({ app_id: { type: 'integer' }, name: S, state: { type: 'string', enum: ['active'] } }),
  });
  assert.deepEqual(breakingChanges(doc(method()), doc(head)), [
    'dev.apps.get: 路由 GET /apps/{app} → GET /apps/{id}',
    'dev.apps.get.response.app_id: 类型 string → integer',
    'dev.apps.get.response.state: 删除枚举值 draft',
  ]);
});

test('should_require_deprecation_before_removing_a_method', () => {
  assert.deepEqual(breakingChanges(doc(method()), doc()), ['dev.apps.get: 删除方法（需先在一个发布中标记 deprecated）']);
  assert.deepEqual(breakingChanges(doc(method({ deprecated: true })), doc()), []);
});

test('should_fail_when_request_gains_a_required_field', () => {
  const base = method({ http: { method: 'POST', path: '/apps' }, request_schema: obj({ name: S }) });
  const head = method({ http: { method: 'POST', path: '/apps' }, request_schema: obj({ name: S, category: S }) });
  assert.deepEqual(breakingChanges(doc(base), doc(head)), ['dev.apps.get.request.category: 请求字段变为必填']);
});

test('should_report_nothing_for_identical_catalogs', async () => {
  const { readFileSync } = await import('node:fs');
  const c = JSON.parse(readFileSync('docs/contracts/catalog.json', 'utf8'));
  assert.deepEqual(breakingChanges(c, structuredClone(c)), []);
});

test('should_compare_nullable_schema_types_without_requiring_the_same_order', () => {
  const response = (type) => obj({ name: { type } });
  const base = doc(method({ response_schema: response(['string', 'null']) }));
  const head = (type) => doc(method({ response_schema: response(type) }));
  assert.deepEqual(breakingChanges(base, head(['null', 'string'])), []);
  assert.deepEqual(breakingChanges(base, head(['number', 'null'])), [
    'dev.apps.get.response.name: 类型 string,null → number,null',
  ]);
  assert.deepEqual(breakingChanges(base, head('string')), [
    'dev.apps.get.response.name: 类型 string,null → string',
  ]);
});
