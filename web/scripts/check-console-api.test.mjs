import assert from 'node:assert/strict';
import { test } from 'node:test';
import ts from 'typescript';
import { checkConsoleApi } from './check-console-api.mjs';

const methods = new Set(['api.auth.menu']);

/** Checks a fixture without loading any application modules. */
function check(body) {
  const source = ts.createSourceFile('route.ts', body, ts.ScriptTarget.Latest, true);
  return checkConsoleApi(source, methods);
}

test('accepts a generated method through the console adapter', () => {
  assert.deepEqual(check(`import { getConsoleApi } from '../request';
    export async function getMenu() {
      const { api, flat } = await getConsoleApi();
      return flat(() => api.auth.menu());
    }`), []);
});

test('rejects handwritten URLs, out-of-surface methods and calls without flat', () => {
  assert.match(check(`export const load = () => fetch('/menu/user');`).join('\n'), /unexpected call fetch/);
  assert.match(check(`export const load = () => flat(() => api.auth.register());`).join('\n'), /generated API call for this surface/);
  assert.match(check('export const load = () => api.auth.menu();').join('\n'), /must be inside flat/);
});
