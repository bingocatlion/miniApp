import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const composeFile = 'deploy/observability/docker-compose.yml';
const platformRules = '/etc/prometheus/alerts.mp.rules.yml';

test('observability compose mounts the platform alert rules and its service configurations', () => {
  const project = JSON.parse(execFileSync('docker', [
    'compose', '-f', composeFile, '--profile', '*', 'config', '--format', 'json',
  ], { cwd: root, encoding: 'utf8' }));

  const prometheusMounts = new Map(project.services.prometheus.volumes.map((volume) => [volume.target, volume]));
  const configs = [
    prometheusMounts.get('/etc/prometheus/prometheus.yml').source,
    fileURLToPath(new URL('../../crates/mp-server/config/prometheus/prometheus.yml', import.meta.url)),
  ];
  const failures = [];
  for (const config of configs) {
    const source = readFileSync(config, 'utf8');
    const ruleFiles = source.split('\nrule_files:\n')[1]?.split(/\n\S/)[0];
    const configured = [...(ruleFiles ?? '').matchAll(/^\s+- (\/etc\/prometheus\/\S+\.yml)$/gm)]
      .map((match) => match[1]);
    if (!configured.includes(platformRules)) failures.push(`${config}: missing ${platformRules}`);
    for (const path of configured) {
      if (!prometheusMounts.has(path)) failures.push(`${config}: no Compose mount for ${path}`);
    }
  }
  for (const [service, config] of Object.entries(project.services)) {
    for (const volume of config.volumes ?? []) {
      if (volume.type === 'bind' && volume.target.startsWith('/etc/') && !existsSync(volume.source)) {
        failures.push(`${service}: missing config bind source ${volume.source}`);
      }
    }
  }
  assert.deepEqual(failures, []);
});
