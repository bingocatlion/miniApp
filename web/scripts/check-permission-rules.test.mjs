import assert from 'node:assert/strict';
import { test } from 'node:test';
import plugin from '../lint/mp.mjs';
import { checkPermissionTemplate } from './check-permission-templates.mjs';

test('permission helper calls report literal codes and accept generated references', () => {
  const seen = [];
  const visitor = plugin.rules['no-literal-perm-code'].create({ report: result => seen.push(result) });
  const literal = { type: 'Literal', value: 'dev.releases.create' };
  const constant = { type: 'MemberExpression', property: { type: 'Identifier', name: 'create' } };
  const check = operand => visitor.CallExpression({
    type: 'CallExpression', callee: { type: 'Identifier', name: 'hasAuth' }, arguments: [operand]
  });
  check(constant);
  check({ type: 'ArrayExpression', elements: [constant, literal] });
  assert.deepEqual(seen, [{ node: literal, messageId: 'constant' }]);
});

test('Vue bindings require generated codes for helpers, directives and dangerous buttons', () => {
  const source = `<script setup></script>
<template>
  <button v-if="hasAuth('dev.releases.create')">Publish</button>
  <button v-auth="[PERM.dev.apps.get, 'dev.releases.create']">Edit</button>
  <GatedButton code="dev.apps.secret.rotate" />
  <GatedButton :code="PERM.dev.apps.secret.rotate" />
  <p>{{ gateReason('dev.apps.secret.rotate') }}</p>
</template>`;
  const diagnostics = checkPermissionTemplate('fixture.vue', source);
  assert.equal(diagnostics.length, 4);
  assert.deepEqual(diagnostics.map(line => Number(line.split(':')[1])), [3, 4, 5, 7]);
});
