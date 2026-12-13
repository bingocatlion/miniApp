import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';

/** Stops the owned process tree before its caller cleans resources or starts another step. */
async function stopCommand(child, processGroup) {
  if (!child.pid) return;
  const target = processGroup ? -child.pid : child.pid;
  const send = (signal) => {
    try { return process.kill(target, signal); }
    catch (error) {
      if (error.code !== 'ESRCH') throw error;
      return false;
    }
  };
  if (!send('SIGTERM')) return;
  const deadline = performance.now() + 5000;
  while (send(0)) {
    if (performance.now() >= deadline) {
      send('SIGKILL');
      return;
    }
    await delay(50);
  }
}

/** Runs a local build or container-start command with bounded process-group cancellation. */
export async function runLocalCommand(command, args, { cwd, env, signal, stdio = 'ignore', timeout }) {
  const stopSignal = timeout ? AbortSignal.any([signal, AbortSignal.timeout(timeout)]) : signal;
  stopSignal.throwIfAborted();
  const processGroup = process.platform !== 'win32';
  const child = spawn(command, args, { cwd, env, stdio, detached: processGroup });
  const closed = once(child, 'close');
  const cancelled = Promise.withResolvers();
  const abort = () => cancelled.resolve(null);
  stopSignal.addEventListener('abort', abort, { once: true });
  try {
    if (stopSignal.aborted) abort();
    const result = await Promise.race([closed, cancelled.promise]);
    if (result === null) {
      await stopCommand(child, processGroup);
      await closed;
    }
    stopSignal.throwIfAborted();
    if (result[0] !== 0) throw new Error('Local acceptance command failed');
  } finally {
    stopSignal.removeEventListener('abort', abort);
  }
}
