import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, copyFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';

// Fixtures are excluded from repo scans; scan copies outside tests/leak to prove the rules fire.
function scan(fixture) {
  const dir = mkdtempSync(join(tmpdir(), 'leak-'));
  copyFileSync(`tests/leak/${fixture}`, join(dir, fixture));
  const report = join(dir, 'report.json');
  const r = spawnSync('gitleaks', ['dir', dir, '--config', '.gitleaks.toml', '--no-banner', '--report-format', 'json', '--report-path', report]);
  return { status: r.status, findings: JSON.parse(readFileSync(report, 'utf8')) };
}

test('should_detect_every_mp_token_format_when_scanning_leak_fixture', () => {
  const { status, findings } = scan('fake_mps.txt');
  assert.equal(status, 1);
  assert.deepEqual(findings.map((f) => f.RuleID).sort(), ['mp-host-key', 'mp-opaque-token', 'mp-opaque-token', 'mp-webhook-secret']);
});

test('should_not_report_mp_sentinel_values', () => {
  const { status, findings } = scan('sentinel_ok.txt');
  assert.equal(status, 0);
  assert.equal(findings.length, 0);
});
