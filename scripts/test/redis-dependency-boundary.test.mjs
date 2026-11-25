import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { test } from 'node:test';

import { redisDependencyViolations } from './redis-dependency-boundary.mjs';

test('only mp-infra directly depends on the Redis driver in workspace manifests', () => {
  const metadata = JSON.parse(execFileSync('cargo', ['metadata', '--locked', '--format-version', '1', '--no-deps'], {
    cwd: new URL('../../', import.meta.url),
    encoding: 'utf8',
  }));
  assert.deepEqual(redisDependencyViolations(metadata), []);
});

test('detects aliases and optional, dev, build, and target-specific dependencies', () => {
  const metadata = {
    workspace_members: ['infra', 'server'],
    packages: [
      { id: 'infra', name: 'mp-infra', dependencies: [{ name: 'redis' }] },
      {
        id: 'server',
        name: 'mp-server',
        dependencies: [
          { name: 'redis', rename: 'redis_sdk', optional: true, target: 'cfg(unix)' },
          { name: 'redis', kind: 'build' },
          { name: 'redis', kind: 'dev' },
          { name: 'unrelated', rename: 'redis' },
        ],
      },
      { id: 'external', name: 'vendor', dependencies: [{ name: 'redis' }] },
    ],
  };
  assert.deepEqual(redisDependencyViolations(metadata), [
    'mp-server directly depends on redis (build)',
    'mp-server directly depends on redis (dev)',
    'mp-server directly depends on redis as redis_sdk (normal, target cfg(unix))',
  ]);
});
