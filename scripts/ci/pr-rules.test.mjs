import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { branchName, commitlint, prCheck, adrCheck } from './pr-rules.mjs';

const body = (red, green) => `## 变更说明\nx\n\n## RED\n${red}\n\n## GREEN\n${green}\n`;
const ADR_OK = '---\nstatus: accepted\ndate: 2026-10-30\n---\n# x\n';

test('should_reject_branch_wip_x_and_accept_feature_branches', () => {
  assert.equal(branchName('wip-x').length, 1);
  assert.deepEqual(branchName('feature/f1-catalog-parser'), []);
});

test('accepts fix and minor-release branches from the CI branch contract', () => {
  assert.deepEqual(branchName('fix/pr-description'), []);
  assert.deepEqual(branchName('release/1.2'), []);
  assert.equal(branchName('release/latest').length, 1);
  assert.equal(branchName('fix/topic/subtopic').length, 1);
});

test('should_reject_commit_update_stuff', () => {
  assert.deepEqual(commitlint(['update stuff', 'feat(f1): parse catalog tables']), ['提交信息不符合 Conventional Commits：update stuff']);
});

test('should_reject_pr_with_empty_red_section', () => {
  assert.deepEqual(prCheck({ title: 'feat: x', body: body('<!-- 先写的测试 -->', 'all green') }, []), ['PR 描述的 ## RED 段为空（AI-TDD §2）']);
});

test('does not count the next heading or HTML comments as evidence', () => {
  for (const red of ['', '\n', '<!-- outline only -->\n']) {
    for (const newline of ['\n', '\r\n']) {
      const description = `## RED\n${red}## GREEN\nall green\n`.replaceAll('\n', newline);
      assert.deepEqual(prCheck({ body: description }, []), ['PR 描述的 ## RED 段为空（AI-TDD §2）']);
    }
  }
  assert.deepEqual(prCheck({ body: body('red output', '') }, []), ['PR 描述的 ## GREEN 段为空（AI-TDD §2）']);
  assert.deepEqual(prCheck({ body: body('red output', 'green output') }, []), []);
});

test('should_require_bugfix_index_for_fix_prs', () => {
  assert.deepEqual(prCheck({ title: 'fix(f2): rls', body: body('red', 'green') }, ['crates/a.rs']), ['fix 类 PR 必须更新 BugFixIndex.md']);
  assert.deepEqual(prCheck({ title: 'fix(f2): rls', body: body('red', 'green') }, ['BugFixIndex.md']), []);
});

test('should_fail_adr_check_when_only_catalog_changes', () => {
  assert.equal(adrCheck({ body: 'x' }, ['docs/detailed-design/api/catalog.md'], { readFile: () => null }).length, 1);
});

test('should_pass_adr_check_when_diff_adds_an_accepted_adr', () => {
  const path = 'docs/adr/0007-new-thing.md';
  const files = ['docs/detailed-design/api/catalog.md', path];
  assert.deepEqual(adrCheck({ body: '' }, files, { addedFiles: [path], readFile: (p) => (p === path ? ADR_OK : null) }), []);
});

test('should_ignore_prs_that_touch_no_controlled_path', () => {
  assert.deepEqual(adrCheck({ body: '' }, ['crates/mp-contract/src/lib.rs'], { readFile: () => null }), []);
});

test('requires a citation when an accepted ADR was edited and accepts a newly added accepted ADR', (t) => {
  const repo = mkdtempSync(join(tmpdir(), 'mp-adr-pr-'));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  const git = (...args) => execFileSync('git', ['-c', 'core.hooksPath=/dev/null', ...args], { cwd: repo, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
  const write = (name, content) => {
    const file = join(repo, name);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, content);
    return file;
  };
  const catalog = 'docs/detailed-design/api/catalog.md';
  const accepted = 'docs/adr/0004-existing.md';
  git('init', '-q');
  git('config', 'user.name', 'ADR test');
  git('config', 'user.email', 'adr-test@example.invalid');
  write(catalog, '# Catalog\n');
  write(accepted, ADR_OK);
  git('add', 'docs');
  git('commit', '-qm', 'docs: add the original contract');
  const base = git('rev-parse', 'HEAD');
  write(catalog, '# Revised catalog\n');
  write(accepted, `${ADR_OK}\nBackground reworded.\n`);
  git('add', 'docs');
  git('commit', '-qm', 'docs: revise the contract');

  const check = (body) => {
    const event = write('pr.json', JSON.stringify({ pull_request: { base: { sha: base }, body } }));
    const script = fileURLToPath(new URL('./pr-rules.mjs', import.meta.url));
    return spawnSync(process.execPath, [script, 'adr-check'], { cwd: repo, encoding: 'utf8', env: { ...process.env, GITHUB_EVENT_PATH: event } });
  };
  const missing = check('');
  assert.equal(missing.status, 1, missing.stdout + missing.stderr);
  assert.match(missing.stderr, /没有新增 status: accepted 的 ADR/);
  assert.equal(check('ADR-0004').status, 0);
  write('docs/adr/0005-new.md', ADR_OK);
  git('add', 'docs');
  git('commit', '-qm', 'docs: add an accepted decision');
  assert.equal(check('').status, 0);
});
