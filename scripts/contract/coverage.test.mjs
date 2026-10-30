import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { coverage } from './coverage.mjs';

const doc = JSON.parse(readFileSync('docs/contracts/catalog.json', 'utf8'));

test('should_report_0_implemented_261_unimplemented_1_no_route_when_nothing_is_mounted', () => {
  assert.deepEqual(coverage(doc, []).counts, { implemented: 0, unimplemented: 261, no_route: 1 });
});

test('should_count_auth_login_implemented_when_mounted_on_all_surfaces', () => {
  const mounted = ['dev', 'tenant', 'admin'].map((surface) => ({ surface, id: 'auth.login' }));
  const r = coverage(doc, mounted);
  assert.equal(r.counts.implemented, 1);
  assert.equal(r.methods.find((m) => m.id === 'auth.login').status, 'implemented');
});

test('should_keep_method_unimplemented_but_show_surface_when_partially_mounted', () => {
  const r = coverage(doc, [{ surface: 'dev', id: 'auth.login' }]);
  const m = r.methods.find((x) => x.id === 'auth.login');
  assert.equal(m.status, 'unimplemented');
  assert.deepEqual(m.surfaces, { dev: true, tenant: false, admin: false });
});

test('should_flag_mounted_ids_outside_the_catalog', () => {
  assert.deepEqual(coverage(doc, [{ surface: 'dev', id: 'dev.apps.clone' }]).unknown_mounted, ['dev.apps.clone']);
});
