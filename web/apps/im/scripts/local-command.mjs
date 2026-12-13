import { execFile, spawn } from 'node:child_process';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';

const run = promisify(execFile);

/** Checks the exact Darwin process group when its zero-signal probe cannot answer. */
async function hasDarwinGroupMembers(groupId) {
  try {
    const { stdout } = await run('/bin/ps', ['-axo', 'pgid=,stat='], { timeout: 1000 });
    return stdout.split('\n').some((line) => {
      const [group, state] = line.trim().split(/\s+/);
      return Number(group) === groupId && !state?.startsWith('Z');
    });
  } catch {
    // An unavailable process table cannot confirm that the group exited.
    return true;
  }
}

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
  const isRunning = async () => {
    try { return send(0); }
    catch (error) {
      if (error.code !== 'EPERM') throw error;
      return processGroup && process.platform === 'darwin' ? hasDarwinGroupMembers(child.pid) : true;
    }
  };
  const deadline = performance.now() + 5000;
  while (await isRunning()) {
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
