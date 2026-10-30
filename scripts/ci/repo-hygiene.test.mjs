import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync } from 'node:fs';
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

test('should_ignore_docs_and_honour_allowlist', () => {
  const root = repo({ 'docs/a.md': 'agent-base reference\n', 'sdk/core/NOTICE': 'Portions from UakWeb\n' });
  assert.deepEqual(brandCheck(root, [{ path: 'sdk/core/NOTICE', term: 'uakweb', reason: 'license notice' }]), []);
});

test('should_fail_on_unused_allowlist_entry', () => {
  const root = repo({ 'crates/x/src/lib.rs': 'clean\n' });
  assert.deepEqual(brandCheck(root, [{ path: 'crates/**', term: 'uakweb', reason: 'x' }]), ['unused allowlist entry: crates/** uakweb']);
});

test('should_reject_upstream_public_p2p_migrations_but_allow_ab_im_p2p', () => {
  const root = repo({
    'db/migrations/2026-05-23-000001_create_p2p_mailbox_items/up.sql': '',
    'db/migrations/0101_ab_im_p2p/up.sql': '',
  });
  assert.deepEqual(p2pCheck(root), ['db/migrations/2026-05-23-000001_create_p2p_mailbox_items']);
});
