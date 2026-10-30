import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { unknownFrontendCodes, unknownServerRoutes } from './outside-catalog.mjs';

const ids = ['dev.apps.list', 'dev.apps.get'];
const web = (content) => {
  const root = mkdtempSync(join(tmpdir(), 'oc-'));
  mkdirSync(join(root, 'web/apps/developer/src'), { recursive: true });
  writeFileSync(join(root, 'web/apps/developer/src/page.vue'), content);
  return root;
};

test('should_fail_when_v_auth_uses_a_code_outside_the_catalog', () => {
  const root = web(`<button v-auth="'dev.apps.clone'">x</button>`);
  assert.deepEqual(unknownFrontendCodes(root, ids), ["web/apps/developer/src/page.vue: 权限码 dev.apps.clone 不在 catalog 中"]);
});

test('should_accept_known_codes_in_v_auth_and_hasAuth', () => {
  const root = web(`<a v-auth="'dev.apps.list'"/><script setup>hasAuth('dev.apps.get')</script>`);
  assert.deepEqual(unknownFrontendCodes(root, ids), []);
});

test('should_report_mounted_routes_outside_the_catalog', () => {
  assert.deepEqual(unknownServerRoutes([{ surface: 'dev', id: 'dev.apps.clone' }, { surface: 'dev', id: 'dev.apps.list' }], ids), ['服务端路由 dev:dev.apps.clone 不在 catalog 中']);
});
