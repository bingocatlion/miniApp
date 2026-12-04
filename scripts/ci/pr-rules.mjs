#!/usr/bin/env node
// PR governance checks (f1 tasks 2.12, 4.12). Each reads the PR from GITHUB_EVENT_PATH plus `git diff --name-only`.
//   node scripts/ci/pr-rules.mjs <branch-name|commitlint|pr-check|adr-check>
import { readFileSync, existsSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { parseFrontMatter } from './adr-lint.mjs';

export const BRANCH_RE = /^((?:feature|fix)\/[a-z0-9][a-z0-9._-]*|release\/\d+\.\d+|master|main|dependabot\/.+)$/;
export const COMMIT_RE = /^(feat|fix|refactor|test|docs|chore|ci|perf|build|revert)(\([a-z0-9._\/-]+\))?!?: \S.{2,}$/;
export const CONTROLLED = [/^docs\/detailed-design\/api\/catalog\.md$/, /^docs\/detailed-design\/_conventions\//, /^docs\/detailed-design\/db\/(schema\.md|state-machines\.md|rls-exempt\.json)$/, /^docs\/contracts\//];

/** Returns the allowed contributor branch formats when the supplied name is invalid. */
export const branchName = (name) => (BRANCH_RE.test(name) ? [] : [`分支名 ${name} 不符合 feature/<change>-<描述>、fix/<描述> 或 release/<主版本.次版本>`]);

export const commitlint = (subjects) => subjects.filter((s) => !COMMIT_RE.test(s)).map((s) => `提交信息不符合 Conventional Commits：${s}`);

/** RED/GREEN sections must be non-empty; fix PRs must touch BugFixIndex.md. */
export function prCheck({ title, body }, files) {
  const markdown = (body ?? '').replaceAll('\r\n', '\n').replace(/<!--[\s\S]*?-->/g, '');
  const out = [];
  const section = (name) => {
    const heading = new RegExp(`^ {0,3}##[ \\t]+${name}[ \\t]*(?:\\n|$)`, 'm').exec(markdown);
    if (!heading) return '';
    const content = markdown.slice(heading.index + heading[0].length);
    return content.split(/^ {0,3}#{1,2}[ \t]+/m, 1)[0].trim();
  };
  if (!section('RED')) out.push('PR 描述的 ## RED 段为空（AI-TDD §2）');
  if (!section('GREEN')) out.push('PR 描述的 ## GREEN 段为空（AI-TDD §2）');
  if (/^fix(\(|:|!)/.test(title ?? '') && !files.includes('BugFixIndex.md')) out.push('fix 类 PR 必须更新 BugFixIndex.md');
  return out;
}

/** Controlled contract paths need a new accepted ADR in the diff or a reference to an existing accepted ADR. */
export function adrCheck({ body }, files, {
  addedFiles = [],
  readFile = (path) => (existsSync(path) ? readFileSync(path, 'utf8') : null),
} = {}) {
  if (!files.some((f) => CONTROLLED.some((re) => re.test(f)))) return [];
  const accepted = (p) => { const t = readFile(p); return t && parseFrontMatter(t)?.status === 'accepted'; };
  const added = addedFiles.filter((f) => /^docs\/adr\/\d{4}-[a-z0-9-]+\.md$/.test(f) && !f.endsWith('0000-template.md'));
  if (added.some(accepted)) return [];
  const refs = [...(body ?? '').matchAll(/ADR-(\d{4})/g)].map((m) => m[1]);
  for (const n of refs) {
    const hit = files.concat(listAdrs()).find((f) => f.startsWith(`docs/adr/${n}-`));
    if (hit && accepted(hit)) return [];
  }
  return ['改动了受控契约路径，但没有新增 status: accepted 的 ADR，也没有在 PR 描述中引用已接受的 ADR（ADR-0004）'];
}

function listAdrs() {
  try { return execFileSync('git', ['ls-files', 'docs/adr'], { encoding: 'utf8' }).split('\n').filter(Boolean); } catch { return []; }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const which = process.argv[2];
  const event = process.env.GITHUB_EVENT_PATH ? JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH, 'utf8')) : {};
  const pr = event.pull_request ?? {};
  const base = pr.base?.sha ?? 'origin/master';
  /** Lists NUL-delimited paths from the same merge-base diff used by the PR checks. */
  const diffFiles = (...options) => execFileSync('git', ['diff', '--name-only', '-z', ...options, `${base}...HEAD`], { encoding: 'utf8' }).split('\0').filter(Boolean);
  const files = () => diffFiles('--no-renames');
  let problems;
  if (which === 'branch-name') problems = branchName(pr.head?.ref ?? process.env.GITHUB_HEAD_REF ?? process.env.GITHUB_REF_NAME ?? '');
  else if (which === 'commitlint') problems = commitlint(execFileSync('git', ['log', '--format=%s', `${base}..HEAD`], { encoding: 'utf8' }).split('\n').filter(Boolean));
  else if (which === 'pr-check') problems = prCheck(pr, files());
  else if (which === 'adr-check') problems = adrCheck(pr, files(), { addedFiles: diffFiles('--find-renames', '--diff-filter=A') });
  else { console.error('usage: pr-rules.mjs <branch-name|commitlint|pr-check|adr-check>'); process.exit(2); }
  for (const p of problems) console.error(p);
  if (problems.length) process.exit(1);
  console.log(`${which}: ok`);
}
