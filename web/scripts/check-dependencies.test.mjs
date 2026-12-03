import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const checker = fileURLToPath(new URL('./check-dependencies.mjs', import.meta.url));

test('the frontend gate rejects cross-app imports and allows shared and same-app imports', t => {
  const root = mkdtempSync(join(tmpdir(), 'console-dependencies-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));

  /** Writes a source module or TypeScript configuration into the disposable workspace. */
  function write(relativePath, contents) {
    const filepath = join(root, relativePath);
    mkdirSync(dirname(filepath), { recursive: true });
    writeFileSync(filepath, contents);
  }

  /** Runs the same dependency check entry point that CI calls. */
  function check() {
    const result = spawnSync(process.execPath, [checker], { cwd: root, encoding: 'utf8' });
    assert.ifError(result.error);
    return { status: result.status, output: result.stdout + result.stderr };
  }

  write('tsconfig.json', JSON.stringify({ compilerOptions: { moduleResolution: 'bundler', module: 'esnext' } }));
  for (const app of ['developer', 'tenant', 'operations', 'website']) {
    write(`apps/${app}/tsconfig.json`, JSON.stringify({
      extends: '../../tsconfig.json',
      compilerOptions: { paths: { '@/*': ['./src/*'], '@developer/*': ['../developer/src/*'] } }
    }));
    write(`apps/${app}/src/index.ts`, 'export type AppProbe = { id: string };');
  }
  write('apps/developer/src/DeveloperPage.vue', '<template><main>Test page</main></template>');
  write('packages/shared/src/index.ts', 'export const localFixture = true;');
  write('apps/tenant/src/local.ts', `
    export type { AppProbe } from '@/index';
    export { localFixture } from '../../../packages/shared/src/index';
  `);

  const allowed = check();
  assert.equal(allowed.status, 0, allowed.output);

  write('apps/tenant/src/foreign-type.ts', "export type { AppProbe } from '@developer/index';");
  write('apps/operations/src/ForeignPage.vue', `
    <script setup lang="ts">
    import { defineAsyncComponent } from 'vue';
    const ForeignPage = defineAsyncComponent(() => import('../../developer/src/DeveloperPage.vue'));
    </script>
    <template><ForeignPage /></template>
  `);
  write('apps/website/src/foreign-package.ts', "export type { AppProbe } from '@mp/tenant/probe';");
  write('packages/shared/src/reverse.ts', "export type { AppProbe } from '../../../apps/tenant/src/index';");

  const rejected = check();
  assert.notEqual(rejected.status, 0, 'the frontend dependency gate must fail on cross-app imports');
  assert.match(rejected.output, /no-cross-app-import[^\n]*foreign-type\.ts/);
  assert.match(rejected.output, /no-cross-app-import[^\n]*ForeignPage\.vue/);
  assert.match(rejected.output, /no-cross-app-import[^\n]*foreign-package\.ts/);
  assert.match(rejected.output, /no-package-to-app-import[^\n]*reverse\.ts/);
});
