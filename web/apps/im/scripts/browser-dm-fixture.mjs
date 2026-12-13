import assert from 'node:assert/strict';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';

/** Signs a real account into one isolated browser and waits for negotiated IM readiness. */
export async function login(browser, origin, user, preparePage) {
  const context = await browser.newContext();
  const page = await context.newPage();
  page.imDiagnostics = [];
  page.on('console', (message) => { if (message.text().startsWith('im_')) page.imDiagnostics.push(message.text()); });
  await page.goto(origin);
  await preparePage?.(page);
  await signIn(page, user);
  return { context, page };
}

/** Authenticates a new or refreshed page through the real browser identity flow. */
export async function signIn(page, user) {
  await page.getByLabel('账号', { exact: true }).fill(user.login_id);
  await page.getByLabel('密码', { exact: true }).fill(user.password);
  await page.getByRole('button', { name: '登录', exact: true }).click();
  const sidebarConnected = page.getByText('已连接', { exact: true });
  const narrowConnected = page.getByRole('status', { name: '连接状态' }).filter({ hasText: '消息连接已建立。' });
  await sidebarConnected.or(narrowConnected).filter({ visible: true }).first().waitFor();
}

/** Opens an authenticated search result using its persisted public username. */
export async function openPeer(page, username, name) {
  await page.getByRole('button', { name: '新建会话', exact: true }).click();
  await page.getByRole('searchbox', { name: '搜索用户' }).fill(username);
  await page.getByRole('button', { name: '搜索', exact: true }).click();
  await page.getByRole('button', { name: `与 ${name} 聊天`, exact: true }).click();
  await page.getByRole('dialog').waitFor({ state: 'hidden' });
  await page.getByLabel('消息', { exact: true }).waitFor();
}

/** Waits for the server-owned public username rather than constructing one in the browser. */
export async function ownUsername(page) {
  await page.waitForFunction(() => /^[a-z0-9]{16}$/.test(document.querySelector('.public-username-label input')?.value ?? ''));
  return page.getByLabel('我的用户名', { exact: true }).inputValue();
}

/** Types each message into the same focused composer, waiting only for local persistence. */
export async function sendConsecutiveTexts(page, messages) {
  const composer = page.getByRole('textbox', { name: '消息', exact: true });
  for (const body of messages) {
    assert.equal(await composer.evaluate((input) => input === document.activeElement), true);
    await page.keyboard.insertText(body);
    assert.equal(await composer.inputValue(), body);
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.querySelector('#message-draft')?.value === '');
  }
  assert.equal(await composer.evaluate((input) => input === document.activeElement), true);
}

/** Seeds exact Wire2 user IDs and optionally an initial private sequence before admitting browsers. */
export async function seedFullWidthHistory({ receipt, sql }, firstSequence) {
  const appId = String(receipt.app_id);
  assert.match(appId, /^[1-9]\d*$/);
  const users = receipt.users;
  for (const user of users) assert.match(user.user_ref, /^[a-zA-Z0-9_]+$/);
  if (firstSequence !== undefined) {
    assert.ok(typeof firstSequence === 'bigint' || typeof firstSequence === 'string',
      'Private sequence must use lossless decimal storage');
    assert.match(String(firstSequence), /^[1-9]\d{0,18}$/);
    assert.ok(BigInt(firstSequence) < 9223372036854775807n);
  }
  for (const [index, user] of users.entries()) {
    await sql(`INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id)
      SELECT id,tenant_id,${9007199254740993n + BigInt(index)} FROM mp_auth.mp_user WHERE user_ref='${user.user_ref}';`);
  }
  if (firstSequence !== undefined) {
    await sql(`INSERT INTO ab_im.im_conversations(tenant_id,app_id,conversation_id,kind,user_lo,user_hi,next_conv_seq)
      SELECT tenant_id,app_id,'dm:9007199254740993:9007199254740994',1,9007199254740993,9007199254740994,${firstSequence}
      FROM ab_im.tenant_app_id_mappings WHERE app_id=${appId};`);
  }
}

/** Creates an isolated gateway fixture whose user IDs and optional sequences exceed 2^53. */
export async function startFullWidthGateway(options, firstSequence) {
  await seedFullWidthHistory({ receipt: options.runtime.receipt, sql: options.sql }, firstSequence);
  return startLocalGatewayRuntime(options);
}
