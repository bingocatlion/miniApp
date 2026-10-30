// Out-of-catalog checks (f1 task 4.10): frontend permission codes and mounted server routes must be catalog ids.
import { readFileSync, readdirSync, lstatSync, existsSync } from 'node:fs';
import { join, relative } from 'node:path';

const SKIP = new Set(['node_modules', 'dist', '.turbo', 'generated']);
// v-auth="'code'", v-auth="`code`", hasAuth('code'), hasAuth("code")
const CODE_PATTERNS = [/v-auth="\s*['`]([a-z][a-z0-9_.]*)['`]\s*"/g, /hasAuth\(\s*['"`]([a-z][a-z0-9_.]*)['"`]\s*\)/g];

function* files(dir) {
  for (const name of readdirSync(dir)) {
    if (SKIP.has(name)) continue;
    const p = join(dir, name); const st = lstatSync(p);
    if (st.isDirectory()) yield* files(p);
    else if (/\.(vue|ts|tsx|js|mjs)$/.test(name)) yield p;
  }
}

/** Frontend permission codes used under `roots` that are not catalog method ids. */
export function unknownFrontendCodes(root, ids, roots = ['web']) {
  const known = new Set(ids); const out = [];
  for (const r of roots) {
    const dir = join(root, r);
    if (!existsSync(dir)) continue;
    for (const f of files(dir)) {
      const text = readFileSync(f, 'utf8');
      for (const re of CODE_PATTERNS) for (const m of text.matchAll(re)) {
        if (!known.has(m[1])) out.push(`${relative(root, f)}: 权限码 ${m[1]} 不在 catalog 中`);
      }
    }
  }
  return out;
}

/** Mounted server routes ({surface,id}) whose id is not a catalog method. Health and version routes are not catalog methods and are not reported by mp-server. */
export function unknownServerRoutes(mounted, ids) {
  const known = new Set(ids);
  return mounted.filter((m) => !known.has(m.id)).map((m) => `服务端路由 ${m.surface}:${m.id} 不在 catalog 中`);
}
