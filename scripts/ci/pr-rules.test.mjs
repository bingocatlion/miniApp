import { test } from 'node:test';
import assert from 'node:assert/strict';
import { branchName, commitlint, prCheck, adrCheck } from './pr-rules.mjs';

const body = (red, green) => `## 变更说明\nx\n\n## RED\n${red}\n\n## GREEN\n${green}\n`;
const ADR_OK = '---\nstatus: accepted\ndate: 2026-10-30\n---\n# x\n';

test('should_reject_branch_wip_x_and_accept_feature_branches', () => {
  assert.equal(branchName('wip-x').length, 1);
  assert.deepEqual(branchName('feature/f1-catalog-parser'), []);
});

test('should_reject_commit_update_stuff', () => {
  assert.deepEqual(commitlint(['update stuff', 'feat(f1): parse catalog tables']), ['提交信息不符合 Conventional Commits：update stuff']);
});

test('should_reject_pr_with_empty_red_section', () => {
  assert.deepEqual(prCheck({ title: 'feat: x', body: body('<!-- 先写的测试 -->', 'all green') }, []), ['PR 描述的 ## RED 段为空（AI-TDD §2）']);
});

test('should_require_bugfix_index_for_fix_prs', () => {
  assert.deepEqual(prCheck({ title: 'fix(f2): rls', body: body('red', 'green') }, ['crates/a.rs']), ['fix 类 PR 必须更新 BugFixIndex.md']);
  assert.deepEqual(prCheck({ title: 'fix(f2): rls', body: body('red', 'green') }, ['BugFixIndex.md']), []);
});

test('should_fail_adr_check_when_only_catalog_changes', () => {
  assert.equal(adrCheck({ body: 'x' }, ['docs/detailed-design/api/catalog.md'], () => null).length, 1);
});

test('should_pass_adr_check_when_diff_adds_an_accepted_adr', () => {
  const files = ['docs/detailed-design/api/catalog.md', 'docs/adr/0007-new-thing.md'];
  assert.deepEqual(adrCheck({ body: '' }, files, (p) => (p === 'docs/adr/0007-new-thing.md' ? ADR_OK : null)), []);
});

test('should_ignore_prs_that_touch_no_controlled_path', () => {
  assert.deepEqual(adrCheck({ body: '' }, ['crates/mp-contract/src/lib.rs'], () => null), []);
});
