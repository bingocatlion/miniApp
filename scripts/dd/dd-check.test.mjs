import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ddCheck } from './dd-check.mjs';

const root = (doc) => {
  const r = mkdtempSync(join(tmpdir(), 'dd-'));
  mkdirSync(join(r, 'docs/adr'), { recursive: true });
  mkdirSync(join(r, 'docs/detailed-design'), { recursive: true });
  writeFileSync(join(r, 'docs/adr/0001-x.md'), '---\nstatus: accepted\ndate: 2026-10-30\n---\n# x\n');
  writeFileSync(join(r, 'docs/detailed-design/a.md'), doc);
  return r;
};

test('should_pass_when_references_resolve', () => {
  assert.deepEqual(ddCheck(root('见 ADR-0001；调用 `dev.apps.list`，字段 `auth.user_info.home_path`；agent-base ADR-0018。')), []);
});

test('should_report_missing_adr_unknown_method_and_wrong_code', () => {
  const p = ddCheck(root('见 ADR-0099；调用 `dev.apps.clone`；`ManifestTokenInvalid`（3400）。'));
  assert.deepEqual(p, [
    'docs/detailed-design/a.md: ADR-0099 不存在',
    'docs/detailed-design/a.md: 方法 ID dev.apps.clone 不在 catalog 中',
    'docs/detailed-design/a.md: ManifestTokenInvalid 的错误码应为 3404，文中写成 3400',
  ]);
});
