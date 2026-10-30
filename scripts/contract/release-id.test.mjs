import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, copyFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { releaseId } from './release-id.mjs';

function repo(withCommit) {
  const dir = mkdtempSync(join(tmpdir(), 'rid-'));
  mkdirSync(join(dir, 'docs/contracts'), { recursive: true });
  copyFileSync('docs/contracts/catalog.json', join(dir, 'docs/contracts/catalog.json'));
  const git = (...a) => spawnSync('git', a, { cwd: dir, encoding: 'utf8' });
  git('init', '-q');
  if (withCommit) { git('add', '.'); git('-c', 'user.email=t@t', '-c', 'user.name=t', 'commit', '-qm', 'x'); }
  return dir;
}

test('should_combine_head_sha12_and_contract_hash_when_repo_has_a_commit', () => {
  const id = releaseId(repo(true));
  assert.match(id, /^[0-9a-f]{12}-[0-9a-f]{8}$/);
});

test('should_fail_when_repo_has_no_commit', () => {
  assert.throws(() => releaseId(repo(false)), /需要至少一个提交/);
});
