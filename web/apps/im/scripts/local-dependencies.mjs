import { execFile } from 'node:child_process';
import { promisify } from 'node:util';

const run = promisify(execFile);

/** Confirms that migration and SQL cleanup address the same disposable loopback PostgreSQL instance. */
export function validateLocalPostgres(databaseUrl, containerInfo) {
  const target = new URL(databaseUrl);
  const bindings = containerInfo?.NetworkSettings?.Ports?.['5432/tcp'] ?? [];
  if (!['postgres:', 'postgresql:'].includes(target.protocol) || target.hostname !== '127.0.0.1'
    || containerInfo?.Config?.Labels?.['mp.test-env'] !== '1'
    || !bindings.length || bindings.some((binding) => binding.HostIp !== '127.0.0.1')) {
    throw new Error('Local acceptance requires labelled loopback PostgreSQL');
  }
  if (!bindings.some((binding) => binding.HostPort === (target.port || '5432'))) {
    throw new Error('PostgreSQL URL does not match the selected disposable container port');
  }
  return target;
}
/** Ensures Redis commands address the same labelled loopback instance as the services. */
export function validateLocalRedis(redisUrl, containerInfo) {
  const target = new URL(redisUrl);
  const bindings = containerInfo?.NetworkSettings?.Ports?.['6379/tcp'] ?? [];
  if (target.protocol !== 'redis:' || target.hostname !== '127.0.0.1'
    || containerInfo?.Config?.Labels?.['mp.test-env'] !== '1'
    || !bindings.length || bindings.some((binding) => binding.HostIp !== '127.0.0.1')) {
    throw new Error('Local acceptance requires labelled loopback Redis');
  }
  if (!bindings.some((binding) => binding.HostPort === (target.port || '6379'))) {
    throw new Error('Redis URL does not match the selected disposable container port');
  }
  return target;
}

/** Runs Redis CLI against the verified container and database without putting the password in argv. */
export async function localRedisCommand(container, redisUrl) {
  const inspection = await run('docker', ['inspect', '--format', '{{json .}}', container], { timeout: 5000 });
  const target = validateLocalRedis(redisUrl, JSON.parse(inspection.stdout));
  const options = ['--raw', '-n', target.pathname.slice(1) || '0'];
  if (target.username) options.push('--user', decodeURIComponent(target.username));
  const credentials = target.password ? ['--env', 'REDISCLI_AUTH'] : [];
  const env = { ...process.env, REDISCLI_AUTH: decodeURIComponent(target.password) };
  return async (...args) => {
    const { stdout } = await run('docker', ['exec', ...credentials, container, 'redis-cli', ...options, ...args],
      { env, timeout: 5000 });
    return stdout;
  };
}
