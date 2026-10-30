#!/usr/bin/env node
// Build-time contract_release_id = <git HEAD sha12>-<contract_hash> (f1 design D10).
// Never written back into committed generated files.
import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { CATALOG_JSON } from './catalog-json.mjs';

export function releaseId(cwd = process.cwd()) {
  const head = spawnSync('git', ['rev-parse', '--verify', '--quiet', 'HEAD'], { cwd, encoding: 'utf8' });
  if (head.status !== 0 || !/^[0-9a-f]{40}$/.test(head.stdout.trim())) {
    throw new Error('contract_release_id 需要至少一个提交（git HEAD 不存在）');
  }
  const { contract_hash } = JSON.parse(readFileSync(`${cwd}/${CATALOG_JSON}`, 'utf8'));
  if (!/^[0-9a-f]{8}$/.test(contract_hash ?? '')) throw new Error(`${CATALOG_JSON} 缺少有效的 contract_hash`);
  return `${head.stdout.trim().slice(0, 12)}-${contract_hash}`;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try { console.log(releaseId()); } catch (e) { console.error(e.message); process.exit(1); }
}
