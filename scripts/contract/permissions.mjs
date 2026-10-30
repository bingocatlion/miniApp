// permissions.json (f1 task 4.7, design D7): dev/tenant entries hand-maintained and validated;
// admin.* generated from the catalog role column; auth/public/dist/oauth/open listed as non-Casbin placeholders.
import { readFileSync, existsSync } from 'node:fs';
import { splitRow } from './parse-catalog.mjs';

export const PERMISSIONS_JSON = 'docs/product/permissions.json';
export const USER_STORIES_MD = 'docs/detailed-design/product/user-stories.md';
export const PLATFORM_ROLES = ['PlatformAdmin', 'PlatformReviewer', 'PlatformFinance', 'PlatformSecurity', 'PlatformOps', 'PlatformAuditor'];

// Catalog §5 role-cell vocabulary (roles follow security/authn-authz.md §6 seeds, ADR-0006).
// Short names are platform roles; PlatformAuditor+ = audit readers per the seed table.
const ROLE_WORD = { Admin: 'PlatformAdmin', Finance: 'PlatformFinance', Security: 'PlatformSecurity', Auditor: 'PlatformAuditor', Reviewer: 'PlatformReviewer', Ops: 'PlatformOps' };
const ROLE_SETS = {
  'PlatformAuditor+': ['PlatformAuditor', 'PlatformSecurity', 'PlatformAdmin'],
};

/** Parse an admin role cell into {roles, secondApprover}. */
export function parseAdminRoles(cell, verb) {
  const roles = new Set(); let second = false;
  const notes = [...cell.matchAll(/（([^）]*)）/g)].map((m) => m[1]);
  for (const n of notes) {
    if (!/第二审批/.test(n)) continue;
    const scoped = n.replace(/第二审批/, '').trim();
    if (!scoped || scoped.split('/').map((s) => s.trim()).includes(verb)) second = true;
  }
  const bare = cell.replace(/（[^）]*）/g, '');
  for (const raw of bare.split('/').map((s) => s.trim()).filter(Boolean)) {
    if (ROLE_SETS[raw]) ROLE_SETS[raw].forEach((r) => roles.add(r));
    else if (PLATFORM_ROLES.includes(raw)) roles.add(raw);
    else if (ROLE_WORD[raw]) roles.add(ROLE_WORD[raw]);
    else throw new Error(`unknown admin role word "${raw}" in cell "${cell}"`);
  }
  return { roles: [...roles], secondApprover: second };
}

/** Initial dev/tenant entries from user-stories appendix A. */
export function appendixSkeleton(path = USER_STORIES_MD) {
  const text = readFileSync(path, 'utf8');
  const blocks = [...text.matchAll(/```json\n([\s\S]*?)\n```/g)].map((m) => m[1]);
  return JSON.parse(blocks.reduce((a, b) => (b.length > a.length ? b : a), ''));
}

const MUTATING = new Set(['POST', 'PUT', 'PATCH', 'DELETE']);
const kindOf = (r) => (r.http && MUTATING.has(r.http.method) ? 'mutation' : 'query');

/** Build the full permissions document. `handwritten` supplies dev/tenant entries and roleSets. */
export function buildPermissions(records, handwritten, catalogLines, contractHash) {
  const methods = {};
  for (const r of records) {
    const ns = r.id.split('.')[0];
    if (ns === 'dev' || ns === 'tenant') {
      if (handwritten.methods[r.id]) methods[r.id] = handwritten.methods[r.id];
      continue;
    }
    if (ns === 'admin') {
      const cell = splitRow(catalogLines[r.line - 1])[2] ?? '';
      const { roles, secondApprover } = r.id.startsWith('admin.inbox.')
        ? { roles: [...PLATFORM_ROLES], secondApprover: false }
        : parseAdminRoles(cell, r.id.split('.').at(-1));
      methods[r.id] = { kind: kindOf(r), roles, ...(secondApprover ? { secondApprover: ['PlatformAdmin', 'PlatformSecurity'] } : {}), generated: true };
      continue;
    }
    methods[r.id] = { kind: kindOf(r), roles: [], casbin: false, auth: r.roles.join(' / ') || 'middleware', generated: true };
  }
  const sorted = Object.fromEntries(Object.keys(methods).sort().map((k) => [k, methods[k]]));
  return { $schema: 'mp-platform/product/permissions@1', catalogVersion: contractHash, roleSets: handwritten.roleSets, methods: sorted };
}

/** Validate a permissions document against catalog records. Returns problems. */
export function checkPermissions(doc, records) {
  const problems = [];
  const ids = new Set(records.map((r) => r.id));
  const keys = new Set(Object.keys(doc.methods ?? {}));
  for (const id of ids) if (!keys.has(id)) problems.push(`${id}: permissions.json 缺少`);
  for (const k of keys) if (!ids.has(k)) problems.push(`${k}: catalog 中不存在`);
  for (const [id, m] of Object.entries(doc.methods ?? {})) {
    const ns = id.split('.')[0];
    if (['dev', 'tenant', 'admin'].includes(ns) && (!Array.isArray(m.roles) || m.roles.length === 0)) problems.push(`${id}: roles 为空`);
    for (const role of m.roles ?? []) {
      if (role.startsWith('@') && !doc.roleSets?.[role.slice(1)]) problems.push(`${id}: 未定义的 roleSet ${role}`);
    }
  }
  return problems;
}

export function loadPermissions(path = PERMISSIONS_JSON) {
  return existsSync(path) ? JSON.parse(readFileSync(path, 'utf8')) : null;
}
