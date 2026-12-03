import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import vue from '@vitejs/plugin-vue';
import { configDefaults, defineConfig } from 'vitest/config';

const workspace = fileURLToPath(new URL('.', import.meta.url));
const consoles = ['developer', 'tenant', 'operations'];
const apps = [...consoles, 'website'];
const coverageGroups = [
  ...apps.flatMap(app => [
    `apps/${app}/src/store/**/*.{js,jsx,ts,tsx,vue}`,
    `apps/${app}/src/{composables,hooks}/**/*.{js,jsx,ts,tsx,vue}`
  ]),
  'packages/console-sdk-adapter/src/vue/**/*.ts',
  'packages/shared/src/async-state/*.ts'
];

/** Runs each suite against the actual application and its own environment. */
function application(name: string) {
  const root = join(workspace, 'apps', name);

  return {
    root,
    resolve: {
      alias: { '@': join(root, 'src'), '~': root },
      dedupe: ['vue', 'pinia']
    },
    define: { BUILD_TIME: JSON.stringify('vitest') },
    plugins: [vue()],
    test: {
      name,
      environment: 'jsdom',
      dir: join(workspace, 'tests', name === 'website' ? 'website' : 'console'),
      setupFiles: name === 'website' ? [] : [join(workspace, 'tests/console/setup.ts')],
      include: ['**/*.test.ts'],
      exclude: [...configDefaults.exclude, ...consoles.filter(surface => surface !== name).map(surface => `**/${surface}-*.test.ts`)]
    }
  };
}

export default defineConfig({
  root: workspace,
  test: {
    projects: [
      ...apps.map(application),
      {
        root: join(workspace, 'packages/console-sdk-adapter'),
        test: { name: 'console-sdk-adapter', environment: 'node', include: ['tests/**/*.test.ts'] }
      },
      {
        root: join(workspace, 'packages/shared'),
        test: { name: 'web-shared', environment: 'jsdom', include: ['tests/**/*.test.ts'] }
      }
    ],
    coverage: {
      provider: 'v8',
      include: coverageGroups,
      reporter: ['text', 'json-summary', 'lcov'],
      thresholds: Object.fromEntries(coverageGroups.map(group => [group, { lines: 70 }]))
    }
  }
});
