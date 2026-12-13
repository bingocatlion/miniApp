import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { createHash, randomUUID, X509Certificate } from 'node:crypto';
import { mkdir, readFile, stat, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';
import { chromium } from 'playwright-core';
import { localRedisCommand, validateLocalPostgres } from './local-dependencies.mjs';
import { listLocalAttachmentBuckets } from './local-minio-fixture.mjs';
import { verifyReceivedMediaHistory } from './received-media-fixture.mjs';

const run = promisify(execFile);
const root = fileURLToPath(new URL('../../../..', import.meta.url));
const postgres = process.env.MP_TEST_ENV_PG_CONTAINER ?? 'standalone-web-im-pg';
const redis = process.env.MP_TEST_ENV_REDIS_CONTAINER ?? 'standalone-web-im-redis';

/** Reads temporary resource names from the verified test database rather than inspecting credentials. */
async function fixtureResources() {
  const query = `SELECT datname FROM pg_database WHERE datname ~ '^web_im_browser_[0-9a-f]{32}$'
    UNION ALL SELECT rolname FROM pg_roles WHERE rolname ~ '^web_im_(auth|gateway)_[0-9a-f]{32}$'
    ORDER BY 1`;
  const { stdout } = await run('docker', ['exec', postgres, 'psql', '-U', 'postgres', '-d', 'postgres',
    '-XAt', '-v', 'ON_ERROR_STOP=1', '-c', query], { timeout: 5000 });
  return new Set(stdout.trim().split('\n').filter(Boolean));
}

/** Boots the same package command available to a local acceptance reviewer. */
async function launchAcceptance(...options) {
  const child = spawn('pnpm', ['--filter', '@mp/im-web', 'start:acceptance', ...options], {
    cwd: root, detached: true, stdio: ['ignore', 'pipe', 'pipe'],
  });
  let pending = '';
  const stopped = new Promise((resolve, reject) => {
    child.once('close', (code) => resolve(code));
    child.once('error', reject);
  });
  // Never print child output, which could include a private failure from a dependency.
  child.stderr.resume();
  const ready = new Promise((resolve, reject) => {
    child.stdout.setEncoding('utf8').on('data', (chunk) => {
      pending += chunk;
      const start = pending.indexOf('\n{');
      const end = pending.indexOf('\n}\n', start + 2);
      if (start < 0 || end < 0) return;
      try { resolve(JSON.parse(pending.slice(start + 1, end + 2))); }
      catch { reject(new Error('Acceptance entry returned an invalid readiness receipt')); }
    });
  });
  /** Sends the normal Ctrl+C signal only to processes created for this run. */
  const stop = async () => {
    if (child.exitCode === null && child.signalCode === null && child.pid) {
      process.kill(-child.pid, 'SIGINT');
    }
    return stopped;
  };
  try {
    const receipt = await Promise.race([
      ready,
      stopped.then(() => { throw new Error('Acceptance entry exited before readiness'); }),
      delay(50_000, undefined, { ref: false }).then(() => { throw new Error('Acceptance entry did not become ready'); }),
    ]);
    assert.equal(receipt.ok, true, 'The real startup preflight must pass');
    return { receipt, stop };
  } catch (error) {
    await stop();
    throw error;
  }
}

/** Opens an observer with only this acceptance run's Wire2 certificate pinned. */
async function launchObserver(receipt) {
  const cert = await readFile(path.join(path.dirname(receipt.accountsFile), 'gateway-cert.pem'));
  const certificate = new X509Certificate(cert);
  assert.equal(certificate.ca, false, 'The loopback certificate must be a TLS server leaf');
  assert.equal(certificate.checkIP('127.0.0.1'), '127.0.0.1');
  const spki = createHash('sha256').update(certificate.publicKey.export({ type: 'spki', format: 'der' })).digest('base64');
  return chromium.launch({
    executablePath: process.env.MP_CHROMIUM_PATH ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    args: [`--ignore-certificate-errors-spki-list=${spki}`],
  });
}

/** Logs one emitted test account into an isolated Chromium context and records the actual Wire2 endpoint. */
async function login(browser, origin, account, sockets) {
  const context = await browser.newContext();
  const page = await context.newPage();
  page.on('websocket', (socket) => sockets.add(socket.url()));
  await page.goto(origin);
  await page.getByLabel('账号', { exact: true }).fill(account.loginId);
  await page.getByLabel('密码', { exact: true }).fill(account.password);
  await page.getByRole('button', { name: '登录', exact: true }).click();
  await page.getByText('已连接', { exact: true }).waitFor();
  const ownName = page.getByLabel('我的用户名', { exact: true });
  await page.waitForFunction(() => /^[a-z0-9]{16}$/.test(document.querySelector('.public-username-label input')?.value ?? ''));
  return { page, username: await ownName.inputValue() };
}

/** Opens a conversation by its peer's server-assigned username. */
async function openPeer(page, username, name) {
  await page.getByRole('button', { name: '新建会话', exact: true }).click();
  await page.getByRole('searchbox', { name: '搜索用户' }).fill(username);
  await page.getByRole('button', { name: '搜索', exact: true }).click();
  await page.getByRole('button', { name: `与 ${name} 聊天`, exact: true }).click();
  await page.getByLabel('消息', { exact: true }).waitFor();
}

/** Proves delivery and the server's actual read receipt on the public acceptance stack. */
async function exchange(sender, receiver, message) {
  await sender.bringToFront();
  await sender.getByLabel('消息', { exact: true }).fill(message);
  await sender.getByRole('button', { name: '发送', exact: true }).click();
  await receiver.bringToFront();
  await receiver.getByRole('log', { name: '聊天记录' }).getByText(message, { exact: true }).waitFor();
  await sender.getByRole('article', { name: '我发送的消息' }).filter({ hasText: message })
    .getByText('已读', { exact: true }).waitFor();
}

/** Waits for Ctrl+C to finish removing only this run's owned files and database objects. */
async function confirmCleanup(receipt, owned) {
  for (let attempt = 0; attempt < 25; attempt++) {
    const db = await fixtureResources();
    const present = await stat(path.dirname(receipt.accountsFile)).then(() => true, (error) => {
      if (error.code === 'ENOENT') return false;
      throw error;
    });
    if (!present && [...owned].every((name) => !db.has(name))) return;
    await delay(200);
  }
  assert.fail('Ctrl+C left acceptance resources behind');
}

test('should run and clean the public private-chat acceptance command twice', { timeout: 180_000 }, async (t) => {
  const inspection = await run('docker', ['inspect', '--format', '{{json .}}', postgres], { timeout: 5000 });
  validateLocalPostgres(process.env.TEST_DATABASE_URL, JSON.parse(inspection.stdout));
  const redisCommand = await localRedisCommand(redis, process.env.MP_TEST_REDIS_URL);
  const unrelatedKey = `mp:web-im:unrelated:${randomUUID()}`;
  t.after(() => redisCommand('UNLINK', unrelatedKey));
  assert.equal((await redisCommand('SET', unrelatedKey, 'retained', 'EX', '240')).trim(), 'OK');
  const attempts = [];
  let previousPasswords;
  for (let attempt = 0; attempt < 2; attempt++) {
    const original = await fixtureResources();
    const { receipt, stop } = await launchAcceptance();
    let owned = new Set();
    try {
      owned = (await fixtureResources()).difference(original);
      const origin = new URL(receipt.webOrigin);
      assert.equal(origin.hostname, '127.0.0.1');
      assert.equal(receipt.accountCount, 3);
      assert.equal((await stat(receipt.accountsFile)).mode & 0o777, 0o600);
      assert.equal([...owned].filter((name) => name.startsWith('web_im_browser_')).length, 1);
      assert.equal([...owned].filter((name) => name.startsWith('web_im_gateway_')).length, 1);
      const roles = [...owned].filter((name) => name.startsWith('web_im_auth_'));
      assert.equal(roles.length, 1);
      const accounts = JSON.parse(await readFile(receipt.accountsFile, 'utf8'));
      assert.equal(accounts.length, 3);
      const passwords = accounts.map((account) => account.password);
      assert.equal(new Set(passwords).size, 3, 'Each test account needs distinct credentials');
      assert.ok(accounts.every((account) => Object.keys(account).sort().join(',') === 'loginId,password'));
      if (previousPasswords) assert.ok(passwords.every((value) => !previousPasswords.includes(value)), 'A restart needs fresh credentials');
      previousPasswords = passwords;

      const browser = await launchObserver(receipt);
      const sockets = new Set();
      try {
        const alice = await login(browser, origin.href, accounts[0], sockets);
        if (attempt === 0) {
          const bob = await login(browser, origin.href, accounts[1], sockets);
          const carol = await login(browser, origin.href, accounts[2], sockets);
          assert.equal(new Set([alice.username, bob.username, carol.username]).size, 3);
          await openPeer(alice.page, bob.username, 'bob');
          await openPeer(bob.page, alice.username, 'alice');
          await exchange(alice.page, bob.page, '你好，Bob');
          await exchange(bob.page, alice.page, '收到，Alice');
        } else {
          const dialogs = alice.page.locator('.conversation-row');
          assert.equal(await dialogs.count(), 0, 'Restarted acceptance data must start empty');
        }
      } finally { await browser.close(); }
      const gateways = [...sockets].map((socket) => new URL(socket)).filter((url) => url.protocol === 'wss:');
      assert.equal(gateways.length, 1);
      assert.equal(gateways[0].hostname, '127.0.0.1');
      const redisPrefix = `mp:web-im:${roles[0]}:`;
      attempts.push({ web_port: Number(origin.port), wire2_port: Number(gateways[0].port),
        generated_accounts: 3, authenticated_accounts: attempt === 0 ? 3 : 1, redisPrefix });
    } finally {
      await stop();
      await confirmCleanup(receipt, owned);
    }
    const { redisPrefix, ...result } = attempts.at(-1);
    const keys = await redisCommand('--scan', '--pattern', `${redisPrefix}*`);
    assert.equal(keys.split('\n').filter(Boolean).length, 0, 'Ctrl+C must remove this runtime Redis namespace');
    assert.equal((await redisCommand('GET', unrelatedKey)).trim(), 'retained', 'Other Redis namespaces must survive shutdown');
    attempts[attempt] = { ...result, cleaned: true };
  }
  const report = { command: 'pnpm --filter @mp/im-web start:acceptance', checked_at: new Date().toISOString(),
    attempts, two_way_chinese_text: true, real_read_receipts: true, existing_wasm_reused: true };
  const directory = path.join(root, 'output/standalone-web-im');
  await mkdir(directory, { recursive: true });
  await writeFile(path.join(directory, 'private-acceptance-entry-receipt.json'), `${JSON.stringify(report, null, 2)}\n`);
});

test('should run the public group acceptance entry twice with isolated group history and clean shutdown', { timeout: 180_000 }, async (t) => {
  const redisCommand = await localRedisCommand(redis, process.env.MP_TEST_REDIS_URL);
  const attempts = [];
  let previousPasswords = [];
  for (let attempt = 0; attempt < 2; attempt++) {
    const baseline = await fixtureResources();
    const { receipt, stop } = await launchAcceptance('--group', '--headless');
    let owned = new Set();
    try {
      owned = (await fixtureResources()).difference(baseline);
      assert.equal(receipt.mode, 'group');
      assert.equal(receipt.accountCount, 3);
      assert.equal(new URL(receipt.webOrigin).hostname, '127.0.0.1');
      assert.equal((await stat(receipt.accountsFile)).mode & 0o777, 0o600);
      assert.equal([...owned].filter((name) => name.startsWith('web_im_browser_')).length, 1);
      assert.equal([...owned].filter((name) => name.startsWith('web_im_gateway_')).length, 1);
      assert.equal([...owned].filter((name) => name.startsWith('web_im_auth_')).length, 1);

      const accounts = JSON.parse(await readFile(receipt.accountsFile, 'utf8'));
      assert.equal(accounts.length, 3);
      assert.ok(accounts.every(({ password }) => !previousPasswords.includes(password)));
      previousPasswords = accounts.map(({ password }) => password);
      const { id, title, history } = receipt.group;
      assert.match(id, /^[1-9][0-9]*$/);
      assert.equal(title, '原生稳定建群验收');
      const [latest, hidden, first] = history.disconnectedReplay;
      assert.ok(BigInt(first) < BigInt(hidden) && BigInt(hidden) < BigInt(latest));
      assert.equal(history.onlinePush, first);
      assert.equal(history.removedStatus, 404);
      assert.deepEqual(history.rejoined, [latest, first]);
      assert.equal(history.freshDeviceDiscoveredGroup, true);
      assert.equal(history.legacyDeviceDiscoveredGroup, true);

      const browser = await launchObserver(receipt);
      const sockets = new Set();
      const usernames = new Set();
      try {
        for (const account of accounts) {
          const { username } = await login(browser, receipt.webOrigin, account, sockets);
          usernames.add(username);
        }
      } finally { await browser.close(); }
      assert.equal(usernames.size, 3);
      const gateway = [...sockets].map((socket) => new URL(socket)).filter((url) => url.protocol === 'wss:');
      assert.equal(gateway.length, 1);
      assert.equal(gateway[0].hostname, '127.0.0.1');
      attempts.push({ webPort: Number(new URL(receipt.webOrigin).port), wire2Port: Number(gateway[0].port),
        browserLogins: usernames.size, groupId: id, title, history });
    } finally {
      await stop();
      await confirmCleanup(receipt, owned);
      for (const role of owned) {
        if (!role.startsWith('web_im_auth_')) continue;
        assert.equal((await redisCommand('--scan', '--pattern', `mp:web-im:${role}:*`)).trim(), '');
      }
    }
    attempts.at(-1).cleaned = true;
  }
  t.diagnostic(JSON.stringify({ groupAcceptance: attempts }));
});

test('should run the public attachment acceptance entry twice with real seeded media and release its resources', { timeout: 180_000 }, async (t) => {
  const redisCommand = await localRedisCommand(redis, process.env.MP_TEST_REDIS_URL);
  const attempts = [];
  for (let attempt = 0; attempt < 2; attempt++) {
    const baseline = await fixtureResources();
    const existingBuckets = await listLocalAttachmentBuckets();
    const { receipt, stop } = await launchAcceptance('--attachments', '--headless');
    let owned = new Set();
    try {
      owned = (await fixtureResources()).difference(baseline);
      assert.equal(receipt.mode, 'attachments');
      assert.equal(receipt.accountCount, 3);
      const origin = new URL(receipt.webOrigin);
      assert.equal(origin.hostname, '127.0.0.1');
      const { bucket, files, outsiderReadDenied, synchronizedMessages } = receipt.attachments;
      assert.match(bucket, /^web-im-attach-[0-9a-f]{32}$/);
      assert.ok((await listLocalAttachmentBuckets()).has(bucket));
      assert.ok(!existingBuckets.has(bucket) && attempts.every((run) => run.bucket !== bucket));
      assert.equal(outsiderReadDenied, 8);
      assert.equal(synchronizedMessages, 8);
      assert.deepEqual(files.map(({ conversation, kind }) => [conversation, kind]),
        ['private', 'group'].flatMap((conversation) => ['photo', 'video', 'audio', 'file'].map((kind) => [conversation, kind])));
      assert.ok(files.every(({ sha256 }) => /^[a-f0-9]{64}$/.test(sha256)));
      assert.equal((await stat(receipt.accountsFile)).mode & 0o777, 0o600);
      const accounts = JSON.parse(await readFile(receipt.accountsFile, 'utf8'));
      assert.equal(accounts.length, 3);
      const browser = await launchObserver(receipt);
      let verifiedHistory;
      try {
        const sockets = new Set();
        const alice = await login(browser, origin.href, accounts[0], sockets);
        const bob = await login(browser, origin.href, accounts[1], sockets);
        const uploadOrigin = await bob.page.evaluate(async () => {
          const response = await fetch('/api/im-auth/config', {
            method: 'POST', headers: { 'content-type': 'application/json' }, body: '{}',
          });
          const data = await response.json();
          return data.attachmentUploadOrigin;
        });
        assert.equal(new URL(uploadOrigin).hostname, '127.0.0.1');
        await openPeer(bob.page, alice.username, 'alice');
        verifiedHistory = files.filter(({ conversation }) => conversation === 'private');
        await verifyReceivedMediaHistory(bob.page, verifiedHistory);
      } finally {
        await browser.close();
      }
      attempts.push({ webPort: Number(origin.port), bucket, files, outsiderReadDenied, synchronizedMessages,
        accounts: accounts.length, privateBrowserHistory: verifiedHistory.length });
    } finally {
      await stop();
      await confirmCleanup(receipt, owned);
      assert.ok(!(await listLocalAttachmentBuckets()).has(receipt.attachments?.bucket));
      for (const role of owned) {
        if (!role.startsWith('web_im_auth_')) continue;
        const keys = await redisCommand('--scan', '--pattern', `mp:web-im:${role}:*`);
        assert.equal(keys.trim(), '', 'Ctrl+C must clear this run’s Redis namespace');
      }
    }
    attempts.at(-1).cleaned = true;
  }
  t.diagnostic(JSON.stringify({ attachmentAcceptance: attempts }));
});
