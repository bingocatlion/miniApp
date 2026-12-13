import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { randomBytes, randomInt } from 'node:crypto';
import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { freeLoopbackPort } from './local-auth-runtime.mjs';

/** Starts a disposable TURN server with only loopback listeners and relay peers. */
export async function withLoopbackTurn(run) {
  const directory = await mkdtemp(path.join(tmpdir(), 'mp-im-browser-turn-'));
  const port = await freeLoopbackPort();
  const firstRelayPort = randomInt(49000, 62000);
  const user = randomBytes(8).toString('hex');
  const secret = randomBytes(18).toString('hex');
  const child = spawn(process.env.IM_TURN_BIN ?? 'turnserver', ['-n', '--listening-ip=127.0.0.1', '--relay-ip=127.0.0.1',
    `--listening-port=${port}`, `--min-port=${firstRelayPort}`, `--max-port=${firstRelayPort + 55}`, '--no-tls', '--no-tcp',
    '--no-tcp-relay', '--relay-threads=1', '--allow-loopback-peers', '--denied-peer-ip=0.0.0.0-255.255.255.255',
    '--allowed-peer-ip=127.0.0.1', '--realm=web-im-test', '--lt-cred-mech', `--user=${user}:${secret}`,
    `--pidfile=${path.join(directory, 'turn.pid')}`, `--userdb=${path.join(directory, 'users.sqlite')}`,
    '--log-file=stdout'], { cwd: directory, stdio: ['ignore', 'pipe', 'pipe'] });
  child.stderr.resume();
  const exited = new Promise((resolve) => { child.once('exit', resolve); child.once('error', resolve); });
  try {
    const ready = new Promise((resolve) => {
      let output = '';
      child.stdout.on('data', (chunk) => {
        output = (output + chunk.toString()).slice(-8192);
        if (output.includes('Relay ports initialization done')) resolve(true);
      });
    });
    const timer = AbortSignal.timeout(5000);
    assert.equal(await Promise.race([ready, exited.then(() => false), once(timer, 'abort').then(() => false)]), true,
      'The disposable TURN server must be ready');
    return await run({ turnUrls: [`turn:127.0.0.1:${port}`], turnUsername: user, turnCredential: secret, expiresAt: Date.now() + 60_000 });
  } finally {
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGTERM');
    await exited;
    await rm(directory, { recursive: true, force: true });
  }
}
