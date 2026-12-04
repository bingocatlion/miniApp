import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { brandCheck } from './brand-check.mjs';
import { p2pCheck } from './migration-p2p-check.mjs';

const repo = (files) => {
  const root = mkdtempSync(join(tmpdir(), 'hyg-'));
  for (const [p, c] of Object.entries(files)) { mkdirSync(join(root, p, '..'), { recursive: true }); writeFileSync(join(root, p), c); }
  return root;
};

test('should_fail_when_code_contains_upstream_brand', () => {
  const root = repo({ 'crates/x/src/lib.rs': '// copied from uakweb\n' });
  assert.deepEqual(brandCheck(root, []), ['crates/x/src/lib.rs:1: "uakweb"']);
});

test('should_reject_vben_in_sdk_code_only', (t) => {
  const root = repo({
    'sdk/core/src/lib.rs': '// Vben integration\n',
    'web/apps/console/src/index.ts': '// Vben integration\n',
  });
  t.after(() => rmSync(root, { recursive: true, force: true }));
  assert.deepEqual(brandCheck(root, []), ['sdk/core/src/lib.rs:1: "Vben"']);
});

test('should_ignore_docs_and_honour_allowlist', () => {
  const root = repo({ 'docs/a.md': 'agent-base reference\n', 'sdk/core/NOTICE': 'Portions from UakWeb\n' });
  assert.deepEqual(brandCheck(root, [{ path: 'sdk/core/NOTICE', term: 'uakweb', reason: 'license notice' }]), []);
});

test('should_fail_on_unused_allowlist_entry', () => {
  const root = repo({ 'crates/x/src/lib.rs': 'clean\n' });
  assert.deepEqual(brandCheck(root, [{ path: 'crates/**', term: 'uakweb', reason: 'x' }]), ['unused allowlist entry: crates/** uakweb']);
});

test('should_accept_only_the_pinned_wire2_fixture_paths_and_the_dependency_lockfile', (t) => {
  const relativePaths = [
    'crates/mp-im-protocol/tests/fixtures/wire2/fields.lock.json',
    'crates/mp-im-protocol/tests/fixtures/wire2/methods.json',
    'crates/mp-im-protocol/tests/fixtures/wire2/vectors/handshake.json',
    'crates/mp-im-protocol/tests/fixtures/wire2/vectors/messages.json',
    'crates/mp-im-protocol/tests/fixtures/wire2/wire.proto',
    'web/pnpm-lock.yaml',
  ];
  const files = Object.fromEntries(relativePaths.map((path) => [
    path, readFileSync(new URL(`../../${path}`, import.meta.url), 'utf8'),
  ]));
  const allowlist = JSON.parse(readFileSync(new URL('./brand-allowlist.json', import.meta.url), 'utf8'));
  const root = repo({ ...files, 'crates/mp-im-protocol/tests/fixtures/wire2/extra.json': '"agentbase"\n' });
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const findings = brandCheck(root, allowlist.entries)
    .filter((finding) => !finding.startsWith('unused allowlist entry: '));
  assert.equal(findings.length, 1, `unexpected findings: ${findings.slice(0, 3).join(', ')}`);
  assert.deepEqual(findings, ['crates/mp-im-protocol/tests/fixtures/wire2/extra.json:1: "agentbase"']);
});

test('should_reject_upstream_public_p2p_migrations_but_allow_ab_im_p2p', () => {
  const root = repo({
    'db/migrations/2026-05-23-000001_create_p2p_mailbox_items/up.sql': '',
    'db/migrations/0101_ab_im_p2p/up.sql': '',
  });
  assert.deepEqual(p2pCheck(root), ['db/migrations/2026-05-23-000001_create_p2p_mailbox_items']);
});
