import assert from 'node:assert/strict';
import { once } from 'node:events';
import { openPeer, ownUsername, signIn } from './browser-dm-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';

/** Observes only the actual WebSocket URL assigned to this isolated Wire2 run. */
export function watchGateway(page, gatewayOrigin) {
  const url = new URL('/ws/integrated', gatewayOrigin);
  url.protocol = 'wss:';
  const sockets = [];
  page.on('websocket', (socket) => { if (socket.url() === url.href) sockets.push(socket); });
  return sockets;
}

/** Captures only the test's own device credential, and matches the server's authenticated binding. */
async function startSignedDevice(page, webOrigin, user) {
  await page.goto(webOrigin);
  const issued = page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions');
  await signIn(page, user);
  const { deviceSession } = await (await issued).json();
  const inspected = await page.request.post(`${webOrigin}/api/im-auth/sessions/inspect`, {
    headers: { origin: webOrigin }, data: { deviceSession },
  });
  assert.equal(inspected.status(), 200);
  const identity = await inspected.json();
  assert.ok(identity.userRef);
  if (user.user_ref) assert.equal(identity.userRef, user.user_ref);
  return { deviceSession, ...identity };
}

/** Runs the same remote logout, wire isolation and stale revision checks against any real local runtime. */
export async function checkManagedDeviceLogout({
  browser, webOrigin, gatewayOrigin, accounts: [account, otherAccount], dropLogoutResponse = false, reportPhase,
}) {
  const contexts = [];
  /** Creates an independent browser enrollment and captures its real Wire2 socket. */
  const openDevice = async (user) => {
    const context = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
    contexts.push(context);
    const page = await context.newPage();
    const sockets = watchGateway(page, gatewayOrigin);
    const identity = await startSignedDevice(page, webOrigin, user);
    assert.equal(sockets.length, 1);
    return { page, sockets, identity };
  };
  try {
    const caller = await openDevice(account);
    const target = await openDevice(account);
    const other = await openDevice(otherAccount);
    assert.notEqual(caller.identity.deviceKeyRef, target.identity.deviceKeyRef);
    assert.equal(caller.identity.userRef, target.identity.userRef);
    assert.notEqual(caller.identity.userRef, other.identity.userRef);
    reportPhase?.('devices_authenticated');
    const history = (device) => device.page.getByRole('log', { name: '聊天记录' });
    const callerName = await ownUsername(caller.page);
    const otherName = await ownUsername(other.page);
    for (const page of [caller.page, target.page]) await openPeer(page, otherName, 'bob');
    await openPeer(other.page, callerName, 'alice');
    const send = async (message) => {
      await caller.page.getByLabel('消息', { exact: true }).fill(message);
      await caller.page.getByRole('button', { name: '发送', exact: true }).click();
      await history(other).getByText(message, { exact: true }).waitFor();
    };
    const earlier = '远程退出前，第二台设备可读';
    await send(earlier);
    await history(target).getByText(earlier, { exact: true }).waitFor();
    await target.page.getByLabel('消息', { exact: true }).fill('第二台设备尚未发送的草稿');

    const listRequest = caller.page.waitForResponse((response) => new URL(response.url()).pathname === '/api/im-auth/sessions/devices');
    await caller.page.getByRole('button', { name: '账号与设备', exact: true }).click();
    const list = await listRequest;
    assert.equal(list.status(), 200, 'Auth must expose the account device list');
    const { devices } = await list.json();
    assert.deepEqual(devices.map(({ deviceKeyRef, isCurrent }) => ({ deviceKeyRef, isCurrent })), [
      { deviceKeyRef: caller.identity.deviceKeyRef, isCurrent: true },
      { deviceKeyRef: target.identity.deviceKeyRef, isCurrent: false },
    ]);
    const targetRevision = devices[1].revision;
    assert.match(targetRevision, /\.\d{6}Z$/);
    reportPhase?.('target_selected');

    // Delay the browser's own session observer so the original close must come from Wire2.
    const inspectUrl = `${webOrigin}/api/im-auth/sessions/inspect`;
    await target.page.route(inspectUrl, (route) => route.fulfill({ status: 503, json: { error: 'test pauses authorization observation' } }));
    const dialog = caller.page.getByRole('dialog', { name: '账号与设备' });
    await dialog.getByRole('button', { name: `退出 浏览器 ${target.identity.deviceKeyRef.slice(-6)}`, exact: true }).click();
    const logoutUrl = `${webOrigin}/api/im-auth/sessions/remove-device`;
    let logoutRequests = 0;
    caller.page.on('request', (request) => { if (request.url() === logoutUrl) ++logoutRequests; });
    let committedStatus;
    if (dropLogoutResponse) await caller.page.route(logoutUrl, async (route) => {
      committedStatus = (await route.fetch()).status();
      await route.abort('failed');
    }, { times: 1 });
    const logout = dropLogoutResponse
      ? caller.page.waitForEvent('requestfailed', (request) => request.url() === logoutUrl)
      : caller.page.waitForResponse((response) => response.url() === logoutUrl);
    await dialog.getByRole('button', { name: '确认退出设备', exact: true }).click();
    const result = await logout;
    assert.equal(dropLogoutResponse ? committedStatus : result.status(), 200);
    reportPhase?.('auth_committed');
    if (dropLogoutResponse) {
      await dialog.getByRole('status').getByText('所选设备已不在当前列表中。', { exact: true }).waitFor();
      reportPhase?.('list_reconciled');
    }
    if (!target.sockets[0].isClosed()) {
      await once(target.sockets[0], 'close', { signal: AbortSignal.timeout(38_000) });
    }
    assert.equal(target.sockets.length, 1);
    assert.equal(caller.sockets[0].isClosed(), false);
    assert.equal(other.sockets[0].isClosed(), false);
    reportPhase?.('target_wire_closed');
    await target.page.unroute(inspectUrl);

    await target.page.getByRole('alert').getByText('登录状态已失效，请重新登录。', { exact: true }).waitFor({ timeout: 22_000 });
    assert.equal(await history(target).count(), 0);
    assert.equal(await target.page.getByLabel('消息', { exact: true }).count(), 0);
    assert.equal((await target.page.request.post(inspectUrl, {
      headers: { origin: webOrigin }, data: { deviceSession: target.identity.deviceSession },
    })).status(), 401);
    await dialog.getByText('没有其他设备', { exact: true }).waitFor();
    await dialog.getByRole('button', { name: '关闭', exact: true }).click();
    const later = '远程退出后，当前设备仍可发消息';
    await send(later);
    await other.page.bringToFront();
    await caller.page.getByRole('article', { name: '我发送的消息' }).filter({ hasText: later }).getByText('已读', { exact: true }).waitFor();
    assert.equal(caller.sockets.length, 1);
    assert.equal(other.sockets.length, 1);
    assert.equal(logoutRequests, 1, 'Reconciliation must not resubmit the remote logout');

    const replacement = await startSignedDevice(target.page, webOrigin, account);
    assert.equal(replacement.deviceKeyRef, target.identity.deviceKeyRef);
    assert.ok(replacement.deviceSession !== target.identity.deviceSession, 'device sign-in must issue a fresh session');
    assert.equal(target.sockets.length, 2);
    const stale = await caller.page.request.post(`${webOrigin}/api/im-auth/sessions/remove-device`, {
      headers: { origin: webOrigin }, data: { deviceSession: caller.identity.deviceSession,
        deviceKeyRef: target.identity.deviceKeyRef, revision: targetRevision },
    });
    assert.equal(stale.status(), 409);
    assert.equal(target.sockets[1].isClosed(), false);
    await openPeer(target.page, otherName, 'bob');
    await history(target).getByText(later, { exact: true }).waitFor();
    assert.equal(await target.page.getByLabel('消息', { exact: true }).inputValue(), '');
    return { engine: browser.browserType().name(), devicesBefore: 2, originalTargetClosed: true,
      callerWire2Preserved: true, otherAccountPreserved: true, afterLogoutDeliveryAndRead: true,
      staleRevisionStatus: 409, reauthenticatedHistory: true, logoutRequests, lostLogoutResponseReconciled: dropLogoutResponse };
  } finally {
    for (const context of contexts) await context.close();
  }
}
