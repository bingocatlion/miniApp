import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { constants } from 'node:fs';
import { access, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { inspectLocalEnvironment, LocalStorageError } from './preflight.mjs';

/** Holds a real local browser runtime only after the shared storage and Docker preflight succeeds. */
export async function runLocalAcceptance({ inspectReady, withRuntime, interact }) {
  const report = await inspectReady();
  if (!report.ok) return report;
  await withRuntime(interact);
  return { ok: true };
}

/** Projects only disposable login credentials, excluding all host and transport secrets. */
export function acceptanceAccounts(receipt) {
  return receipt.users.map((user) => ({ loginId: user.login_id, password: user.password }));
}
/** Opens the isolated browser sessions and retains all owned resources until stopped. */
async function interactWithBrowser({ browser, webOrigin, runtime, attachments, group }, signal) {
  let stopped;
  const done = new Promise((resolve) => { stopped = resolve; });
  browser.once('disconnected', stopped);
  signal.addEventListener('abort', stopped, { once: true });
  try {
    if (signal.aborted) return;
    const accounts = acceptanceAccounts(runtime.receipt);
    const accountsFile = path.join(runtime.directory, 'browser-accounts.json');
    await writeFile(accountsFile, JSON.stringify(accounts, null, 2), { mode: 0o600, flag: 'wx' });
    for (const user of group ? accounts : accounts.slice(0, 2)) {
      if (signal.aborted) return;
      const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
      const page = await context.newPage();
      await page.goto(webOrigin);
      await page.getByLabel('账号', { exact: true }).fill(user.loginId);
      await page.getByLabel('密码', { exact: true }).fill(user.password);
    }
    process.stdout.write(`${JSON.stringify({ ok: true, webOrigin, accountsFile, accountCount: accounts.length,
      ...(attachments && { mode: 'attachments', attachments }),
      ...(group && { mode: 'group', group }),
      message: '测试账号已准备。登录后可验收，Ctrl+C 关闭并清理本次环境。' }, null, 2)}\n`);
    if (!signal.aborted) await done;
  } finally {
    browser.off('disconnected', stopped);
    signal.removeEventListener('abort', stopped);
  }
}

/** Checks that an existing native probe can run before allocating its fixture resources. */
async function acceptanceProbe(errorName) {
  const binary = process.env.IM_NATIVE_GROUP_PROBE_BIN;
  try {
    if (!binary || !path.isAbsolute(binary)) throw new Error();
    await access(binary, constants.X_OK);
    return binary;
  } catch {
    throw Object.assign(new Error('IM_NATIVE_GROUP_PROBE_BIN must name a compiled executable'), { name: errorName });
  }
}

/** Seeds one group through Auth and Wire2 and verifies the history viewers will open. */
async function withGroupAcceptance(withRuntime, action, signal) {
  const binary = await acceptanceProbe('GroupProbeUnavailable');
  const { credentialProxy, enroll, runProbe } = await import('./native-group-fixture.mjs');
  return withRuntime(async (session) => {
    if (signal.aborted) return;
    const { runtime, additional } = session;
    const proxy = await credentialProxy(runtime);
    let receipt;
    try {
      const [alice, bob, carol] = runtime.receipt.users;
      const identities = [];
      for (const user of [alice, bob, carol, bob, bob]) {
        if (signal.aborted) return;
        identities.push(await enroll(runtime, user));
      }
      receipt = await runProbe(binary, {
        auth_proxy: proxy.origin,
        gateway: `${additional.origin.replace('https:', 'wss:')}/ws/integrated`,
        app_ref: runtime.receipt.host_ref,
        operation: randomUUID(),
        storage_root: path.join(runtime.directory, 'native-group-acceptance'),
        identities: identities.slice(0, 3),
        cold_device: identities[3],
        legacy_device: identities[4],
        verify_history: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'));
    } finally {
      await proxy.stop();
    }
    if (signal.aborted) return;
    const { group_id: id, views, history } = receipt;
    assert.match(id, /^[1-9][0-9]*$/);
    assert.equal(views.length, 3);
    const title = views[0].title;
    assert.ok(title && views.every((view) => view.group_id === id && view.title === title && view.members === 3));
    const [latest, hidden, first] = history.disconnected_replay;
    assert.ok(BigInt(first) < BigInt(hidden) && BigInt(hidden) < BigInt(latest));
    assert.equal(history.online_push, first);
    assert.equal(history.removed_status, 404);
    assert.deepEqual(history.rejoined, [latest, first]);
    assert.equal(history.fresh_device_discovered_group, true);
    assert.equal(history.legacy_device_discovered_group, true);
    return action({ ...session, group: { id, title, history: {
      onlinePush: first, disconnectedReplay: history.disconnected_replay, removedStatus: history.removed_status,
      rejoined: history.rejoined, freshDeviceDiscoveredGroup: history.fresh_device_discovered_group,
      legacyDeviceDiscoveredGroup: history.legacy_device_discovered_group,
    } } });
  });
}

/** Holds a dedicated bucket and a seeded media matrix for the interactive attachment session. */
async function withAttachmentAcceptance(action, signal, options) {
  const binary = await acceptanceProbe('AttachmentProbeUnavailable');
  const { withLocalBrowserRuntime } = await import('./local-browser-fixture.mjs');
  const { startLocalGatewayRuntime } = await import('./local-gateway-runtime.mjs');
  const { withLocalMinioBucket } = await import('./local-minio-fixture.mjs');
  const { seedAttachmentMedia } = await import('./received-media-fixture.mjs');
  if (signal.aborted) return;
  return withLocalMinioBucket((attachmentStorage, { listKeys }) => withLocalBrowserRuntime(async (context) => {
    if (signal.aborted) return;
    const page = await context.browser.newPage();
    let media;
    try {
      await page.goto(context.webOrigin);
      media = await seedAttachmentMedia(context, page, binary, listKeys);
    } finally {
      await page.context().close();
    }
    if (signal.aborted) return;
    const { fixtures, receipt } = media;
    const attachments = {
      bucket: attachmentStorage.MP_TEST_ATTACHMENT_S3_BUCKET,
      groupId: receipt.group_id,
      groupTitle: '附件联验群',
      outsiderReadDenied: receipt.outsider_read_denied,
      synchronizedMessages: receipt.synchronized_messages,
      files: receipt.files.map((file) => ({
        ...file, filename: fixtures.find((fixture) => fixture.kind === file.kind).filename,
      })),
    };
    return action({ ...context, attachments });
  }, {
    ...options,
    attachmentUploadOrigin: attachmentStorage.MP_TEST_ATTACHMENT_S3_ENDPOINT,
    setupRuntime: async (runtime) => ({
      ...await startLocalGatewayRuntime({ ...runtime, attachmentStorage, attachmentDirectUpload: true }),
      sql: runtime.sql,
    }),
  }));
}

/** Runs the guarded native-process acceptance without compiling WASM or changing existing containers. */
async function main() {
  const controller = new AbortController();
  /** Requests cleanup through the fixture rather than terminating its owned processes abruptly. */
  const stop = () => controller.abort();
  process.on('SIGINT', stop); process.on('SIGTERM', stop);
  const options = { headless: process.argv.includes('--headless'), handleBrowserSignals: false };
  try {
    const result = await runLocalAcceptance({
      inspectReady: inspectLocalEnvironment,
      withRuntime: async (action) => {
        if (process.argv.includes('--attachments')) return withAttachmentAcceptance(action, controller.signal, options);
        const { withLocalBrowserRuntime } = await import('./local-browser-fixture.mjs');
        const { startLocalGatewayRuntime } = await import('./local-gateway-runtime.mjs');
        const runtime = (interact) => withLocalBrowserRuntime(interact, {
          ...options, setupRuntime: startLocalGatewayRuntime,
        });
        if (process.argv.includes('--group')) return withGroupAcceptance(runtime, action, controller.signal);
        return runtime(action);
      },
      interact: (context) => interactWithBrowser(context, controller.signal),
    });
    if (!result.ok) {
      process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
      process.exitCode = 1;
    }
  } catch (error) {
    if (error instanceof LocalStorageError) process.stdout.write(`${JSON.stringify(error.report, null, 2)}\n`);
    // Child-process errors may embed credentials in argv or output; do not print their raw messages.
    else process.stderr.write(`Local IM acceptance failed (${error instanceof Error ? error.name : 'Error'}).\n`);
    process.exitCode = 1;
  } finally {
    process.off('SIGINT', stop); process.off('SIGTERM', stop);
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await main();
