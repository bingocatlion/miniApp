import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { login, openPeer, ownUsername, sendConsecutiveTexts, signIn, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';

test('should cancel a pending contact selection without switching the current chat when the real gateway answers', { timeout: 90_000 }, async (t) => {
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const contexts = [];
    let held = null;
    try {
      const pages = [];
      for (const [index, user] of runtime.receipt.users.entries()) {
        const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
        contexts.push(context);
        const page = await context.newPage();
        if (index === 0) await page.routeWebSocket('**/ws/integrated', (socket) => {
          const server = socket.connectToServer();
          server.onMessage((message) => {
            if (held) {
              held.frames.push(() => socket.send(message));
              held.received();
            } else socket.send(message);
          });
        });
        pages.push(page);
        await page.goto(webOrigin);
        await signIn(page, user);
      }
      const [alice, bob, carol] = pages;
      const [aliceName, bobName, carolName] = await Promise.all(pages.map(ownUsername));
      await openPeer(alice, bobName, 'bob');
      await openPeer(bob, aliceName, 'alice');
      const history = alice.getByRole('log', { name: '聊天记录' });
      const composer = alice.getByLabel('消息', { exact: true });
      await bob.getByLabel('消息', { exact: true }).fill('取消前的真实私聊');
      await bob.getByRole('button', { name: '发送', exact: true }).click();
      await alice.bringToFront();
      await history.getByText('取消前的真实私聊', { exact: true }).waitFor();
      await bob.getByRole('article').filter({ hasText: '取消前的真实私聊' }).getByText('已读', { exact: true }).waitFor();
      await alice.waitForURL(/\/im\/c\/conv_/);
      const originalUrl = alice.url();
      const draft = '仍在原会话里的草稿';
      await composer.fill(draft);

      for (const method of ['escape', 'button']) {
        const filter = alice.getByRole('searchbox', { name: '搜索会话', exact: true });
        await filter.fill(carolName);
        const opener = method === 'escape' ? filter : alice.getByRole('button', { name: '新建会话', exact: true });
        if (method === 'escape') await filter.press('Enter');
        else await opener.click();
        const dialog = alice.getByRole('dialog', { name: '新建会话' });
        if (method === 'button') {
          await dialog.getByRole('searchbox', { name: '搜索用户', exact: true }).fill(carolName);
          await dialog.getByRole('button', { name: '搜索', exact: true }).click();
        }
        const result = dialog.getByRole('button', { name: '与 carol 聊天', exact: true });
        await result.waitFor();

        const reply = Promise.withResolvers();
        held = { frames: [], received: reply.resolve };
        await result.click();
        const timeout = AbortSignal.timeout(8_000);
        await Promise.race([reply.promise, new Promise((_, reject) => {
          timeout.addEventListener('abort', () => reject(new Error('Expected a held gateway response')), { once: true });
        })]);
        const cancel = dialog.getByRole('button', { name: '取消', exact: true });
        assert.equal(await cancel.isEnabled(), true, 'Contact selection must remain cancellable while the gateway response is held');
        if (method === 'escape') await alice.keyboard.press('Escape');
        else await cancel.click();
        await dialog.waitFor({ state: 'hidden' });
        assert.equal(await opener.evaluate((element) => element === document.activeElement), true, `${method} must restore focus to its opener`);
        assert.equal(await filter.inputValue(), carolName);

        const frames = held.frames;
        held = null;
        assert.ok(frames.length > 0);
        frames.forEach((deliver) => deliver());
        await alice.getByRole('button', { name: '联系人资料', exact: true }).click();
        const profile = alice.getByRole('dialog', { name: '联系人资料' });
        await profile.getByText(bobName, { exact: true }).waitFor();
        await profile.getByRole('button', { name: '关闭', exact: true }).click();
        assert.equal(alice.url(), originalUrl);
        assert.equal(await composer.inputValue(), draft);
        await history.getByText('取消前的真实私聊', { exact: true }).waitFor();
      }

      await openPeer(alice, carolName, 'carol');
      await alice.getByRole('heading', { name: 'carol', exact: true }).waitFor();
      assert.equal(await composer.inputValue(), '');
      t.diagnostic(JSON.stringify({ browserEngine, realAuthAndWire2: true, cancelledBy: ['escape', 'button'],
        originalConversationRetained: true, originalDraftRetained: true, originalMessageRead: true, laterSelectionSucceeded: true }));
    } finally { await Promise.all(contexts.map((context) => context.close())); }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)), setupRuntime: startLocalGatewayRuntime });
});

test('should_keep_the_live_composer_visible_and_history_anchored_during_emulated_mobile_keyboard_changes', {timeout:180_000}, async(t)=>{
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  await withLocalBrowserRuntime(async({browser,webOrigin,runtime,additional})=>{
    const sessions = [];
    try {
      for (const user of runtime.receipt.users.slice(0, 2)) {
        const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
        const page = await context.newPage();
        sessions.push({ context, page });
        await page.goto(webOrigin);
        await signIn(page, user);
      }
      const [alice, bob] = sessions;
      const username=await ownUsername(bob.page);
      await bob.page.getByRole('button',{name:'退出登录',exact:true}).click();
      await bob.page.getByRole('heading',{name:'登录消息'}).waitFor();
      await alice.page.setViewportSize({width:390,height:844});
      await openPeer(alice.page,username,'bob');
      await alice.page.bringToFront();
      const input=alice.page.getByLabel('消息',{exact:true});
      for(let index=1;index<=8;index++) {
        await input.fill(`可视区历史 ${index}\n${'用于验证键盘弹出后的阅读位置。\n'.repeat(6)}`);
        await input.press('Enter');
        await alice.page.waitForFunction(()=>document.querySelector('#message-draft')?.value==='');
      }
      await alice.page.getByRole('article').filter({hasText:'可视区历史 8'}).waitFor();
      await alice.page.locator('.composer-hint').getByText('Enter 发送 · Shift + Enter 换行',{exact:true}).waitFor();
      await input.fill('键盘变化中的未发送草稿'); await input.focus();
      // Start the resize at the conversation tail. The visible optimistic message does not
      // guarantee the browser has applied the final scroll position after the send receipt.
      await alice.page.getByRole('log',{name:'聊天记录'}).evaluate((timeline)=>{
        timeline.scrollTop=timeline.scrollHeight;
        timeline.dispatchEvent(new Event('scroll'));
      });
      // The browser supplies the real application layout; only the soft-keyboard viewport signal is emulated.
      await alice.page.evaluate(()=>{
        window.imKeyboardFrame={height:420,top:24,scale:1};
        Object.defineProperties(visualViewport,{
          height:{configurable:true,get:()=>window.imKeyboardFrame.height},
          offsetTop:{configurable:true,get:()=>window.imKeyboardFrame.top},
          scale:{configurable:true,get:()=>window.imKeyboardFrame.scale},
        });
        visualViewport.dispatchEvent(new Event('resize'));
      });
      await alice.page.waitForFunction(()=>{
        const shell=document.querySelector('.chat-shell').getBoundingClientRect();
        const composer=document.querySelector('.message-composer').getBoundingClientRect();
        const history=document.querySelector('.message-list');
        return shell.top===24 && shell.height===420 && composer.bottom<=444 && composer.top>=24 &&
          history.scrollHeight-history.clientHeight-history.scrollTop<=2;
      });
      assert.equal(await input.inputValue(),'键盘变化中的未发送草稿');
      assert.equal(await input.evaluate((element)=>element===document.activeElement),true);
      const anchor=await alice.page.evaluate(()=>{
        const history=document.querySelector('.message-list'); history.scrollTop=0; history.dispatchEvent(new Event('scroll'));
        return history.querySelector('article').getBoundingClientRect().top-history.getBoundingClientRect().top;
      });
      await alice.page.evaluate(()=>{window.imKeyboardFrame.height=340;window.imKeyboardFrame.top=44;visualViewport.dispatchEvent(new Event('scroll'));});
      await alice.page.waitForFunction(()=>document.querySelector('.chat-shell').getBoundingClientRect().height===340);
      const retained=await alice.page.evaluate(()=>{
        const history=document.querySelector('.message-list');
        return {top:history.scrollTop,anchor:history.querySelector('article').getBoundingClientRect().top-history.getBoundingClientRect().top};
      });
      assert.equal(retained.top,0); assert.ok(Math.abs(retained.anchor-anchor)<=2);
      if (browserEngine === 'chromium') {
        const evidence=new URL('../../../../output/standalone-web-im/',import.meta.url); await mkdir(evidence,{recursive:true});
        await alice.page.screenshot({path:fileURLToPath(new URL('mobile-keyboard-viewport.png',evidence)),fullPage:true});
      }
      await alice.page.evaluate(()=>{window.imKeyboardFrame.scale=2;visualViewport.dispatchEvent(new Event('resize'));});
      await alice.page.waitForFunction(()=>document.querySelector('.chat-shell').style.height==='');
      await alice.page.evaluate(()=>{window.imKeyboardFrame={height:844,top:0,scale:1};visualViewport.dispatchEvent(new Event('resize'));});
      await alice.page.waitForFunction(()=>document.querySelector('.chat-shell').getBoundingClientRect().height===844);
      assert.equal(await input.inputValue(),'键盘变化中的未发送草稿');
      t.diagnostic(JSON.stringify({ browserEngine, viewportWidth: 390, emulatedKeyboardHeights: [420, 340],
        focusedDraftRetained: true, historyAnchorRetained: true, normalLayoutRecoveredAfterZoom: true }));
    } finally { await Promise.all(sessions.map(({ context }) => context.close())); }
  },{browserEngine, setupRuntime:startLocalGatewayRuntime});
});

/** Reads only the enrolled browser device ID, leaving private key material in the browser. */
async function browserDeviceId(page) {
  return page.evaluate(async () => {
    const name = 'mp-im-browser-device-v1';
    if (!(await indexedDB.databases()).some((database) => database.name === name)) throw new Error('Missing enrolled device');
    const database = await new Promise((resolve, reject) => {
      const request = indexedDB.open(name);
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    try {
      return await new Promise((resolve, reject) => {
        const request = database.transaction('keys').objectStore('keys').get('device');
        request.onsuccess = () => resolve(request.result?.deviceId);
        request.onerror = () => reject(request.error);
      });
    } finally { database.close(); }
  });
}

test('should recover full-width private history on the same device after a real disconnect and refresh', { timeout: 180_000 }, async () => {
  const firstSequence = 9007199254741001n;
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const [aliceUser, bobUser] = runtime.receipt.users;
    const alice = await login(browser, webOrigin, aliceUser);
    let blocked = false;
    let deniedLinks = 0;
    let realLinks = 0;
    let closeBob = () => {};
    let reportDenied;
    const denied = new Promise((resolve) => { reportDenied = resolve; });
    const bob = await login(browser, webOrigin, bobUser, (page) => page.routeWebSocket('**/ws/integrated', (socket) => {
      if (blocked) {
        deniedLinks++;
        reportDenied();
        socket.close({ code: 1013, reason: 'fixture offline' });
        return;
      }
      realLinks++;
      const server = socket.connectToServer();
      closeBob = () => {
        server.close({ code: 1012, reason: 'fixture disconnect' });
        socket.close({ code: 1012, reason: 'fixture disconnect' });
      };
    }));
    const texts = ['断线前已读', '离线消息一', '离线消息二', '重新连接交界消息', '恢复后的实时消息', '刷新前离线消息'];
    const sidebarStatus = bob.page.getByRole('complementary', { name: '消息导航' }).getByRole('status');
    const history = bob.page.getByRole('log', { name: '聊天记录' });
    /** Waits for the sender's server receipt before treating an offline message as committed. */
    const send = async (text) => {
      await alice.page.bringToFront();
      await alice.page.getByLabel('消息', { exact: true }).fill(text);
      await alice.page.getByRole('button', { name: '发送', exact: true }).click();
      await alice.page.getByRole('log', { name: '聊天记录' }).getByText(text, { exact: true }).waitFor();
      await alice.page.locator('.composer-hint').getByText('Enter 发送 · Shift + Enter 换行', { exact: true }).waitFor();
    };
    /** Confirms exact server positions and message order without converting positions to Number. */
    const verifyHistory = async (length) => {
      await bob.page.bringToFront();
      await history.getByText(texts[length - 1], { exact: true }).waitFor();
      assert.deepEqual(await history.locator('article p').allTextContents(), texts.slice(0, length));
      const positions = await history.locator('article').evaluateAll((rows) => rows.map((row) => row.dataset.messageSequence));
      assert.deepEqual(positions, Array.from({ length }, (_, index) => String(firstSequence + BigInt(index))));
    };
    try {
      const aliceName = await ownUsername(alice.page);
      const bobName = await ownUsername(bob.page);
      const initialDevice = await browserDeviceId(bob.page);
      assert.ok(initialDevice);
      await openPeer(alice.page, bobName, 'bob');
      await openPeer(bob.page, aliceName, 'alice');
      await send(texts[0]);
      await verifyHistory(1);
      await alice.page.getByRole('article', { name: '我发送的消息' }).filter({ hasText: texts[0] })
        .getByText('已读', { exact: true }).waitFor();

      blocked = true;
      const priorLinks = realLinks;
      closeBob();
      await sidebarStatus.getByText('正在重连…', { exact: true }).waitFor({ timeout: 8_000 });
      await history.getByText(texts[0], { exact: true }).waitFor();
      await bob.page.getByLabel('消息', { exact: true }).fill('断线时保留的草稿');
      await send(texts[1]);
      await send(texts[2]);
      await Promise.race([denied, delay(10_000, undefined, { ref: false }).then(() => assert.fail('Recipient did not retry the disconnected gateway'))]);
      assert.equal(realLinks, priorLinks);
      assert.equal(await history.getByRole('article').count(), 1);
      blocked = false;
      await send(texts[3]);
      await verifyHistory(4);
      await sidebarStatus.getByText('已连接', { exact: true }).waitFor();
      assert.ok(deniedLinks > 0);
      assert.ok(realLinks > priorLinks);
      assert.equal(await bob.page.getByLabel('消息', { exact: true }).inputValue(), '断线时保留的草稿');
      await send(texts[4]);
      await verifyHistory(5);

      blocked = true;
      closeBob();
      await sidebarStatus.getByText('正在重连…', { exact: true }).waitFor({ timeout: 8_000 });
      await send(texts[5]);
      await bob.page.reload();
      blocked = false;
      await signIn(bob.page, bobUser);
      assert.equal(await ownUsername(bob.page), bobName);
      assert.ok(await browserDeviceId(bob.page) === initialDevice, 'Refresh must reuse the enrolled browser device');
      await bob.page.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /alice/ }).click();
      await verifyHistory(6);
      await alice.page.getByRole('article', { name: '我发送的消息' }).filter({ hasText: texts[5] })
        .getByText('已读', { exact: true }).waitFor();

      const evidence = new URL('../../../../output/standalone-web-im/', import.meta.url);
      await mkdir(evidence, { recursive: true });
      await writeFile(fileURLToPath(new URL('private-reconnect-receipt.json', evidence)), `${JSON.stringify({
        checked_at: new Date().toISOString(), same_page_recovered: 3, refreshed_device_recovered: 1,
        same_browser_device: true, realtime_after_reconnect: true,
        history_entries: texts.length, first_sequence: String(firstSequence), last_sequence: String(firstSequence + 5n),
        real_links: realLinks, refused_links: deniedLinks, duplicate_count: 0, last_read_receipt: true,
      }, null, 2)}\n`);
    } catch (error) {
      console.info('reconnect fixture', JSON.stringify({ accepted: realLinks, refused: deniedLinks,
        status: await sidebarStatus.textContent({ timeout: 1000 }).catch(() => 'not visible') }));
      throw error;
    } finally {
      await alice.context.close();
      await bob.context.close();
    }
  }, { setupRuntime: (options) => startFullWidthGateway(options, firstSequence) });
});

test('should_deliver_chinese_text_in_both_directions_and_display_real_peer_read_receipts', { timeout: 180_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const alice = await login(browser, webOrigin, runtime.receipt.users[0]);
    const bob = await login(browser, webOrigin, runtime.receipt.users[1]);
    try {
      const aliceName = await ownUsername(alice.page);
      const bobName = await ownUsername(bob.page);
      assert.notEqual(aliceName, bobName);
      await openPeer(alice.page, bobName, 'bob');
      await openPeer(bob.page, aliceName, 'alice');
      await alice.page.bringToFront();
      await alice.page.getByLabel('消息', { exact: true }).fill('你好，Bob 👋');
      await alice.page.getByRole('button', { name: '发送', exact: true }).click();
      await bob.page.bringToFront();
      await bob.page.getByRole('log', { name: '聊天记录' }).getByText('你好，Bob 👋', { exact: true }).waitFor();
      await alice.page.getByRole('article', { name: '我发送的消息' }).filter({ hasText: '你好，Bob 👋' }).getByText('已读', { exact: true }).waitFor();
      await bob.page.getByLabel('消息', { exact: true }).fill('收到，Alice');
      await bob.page.getByRole('button', { name: '发送', exact: true }).click();
      await alice.page.bringToFront();
      await alice.page.getByRole('log', { name: '聊天记录' }).getByText('收到，Alice', { exact: true }).waitFor();
      await bob.page.getByRole('article', { name: '我发送的消息' }).filter({ hasText: '收到，Alice' }).getByText('已读', { exact: true }).waitFor();
      // tweb-style wide plates and single-column mobile navigation use the same live session.
      assert.deepEqual(await alice.page.getByRole('log', { name: '聊天记录' }).locator('article p').allTextContents(), ['你好，Bob 👋','收到，Alice']);
      const desktop = await alice.page.evaluate(() => ({ sidebar: document.querySelector('.chat-sidebar').getBoundingClientRect().width,
        header: document.querySelector('.chat-header').getBoundingClientRect().width }));
      assert.equal(desktop.sidebar, 360);
      assert.ok(desktop.header <= 760);
      await alice.page.setViewportSize({ width: 390, height: 844 });
      assert.equal(await alice.page.getByRole('complementary', { name: '消息导航' }).isVisible(), false);
      await alice.page.getByLabel('消息', { exact: true }).fill('尚未发送的草稿');
      await alice.page.getByRole('button', { name: '返回会话列表' }).click();
      assert.equal(await alice.page.getByRole('main', { name: '消息会话' }).isVisible(), false);
      await alice.page.locator('.conversation-row.is-selected').click();
      assert.equal(await alice.page.getByLabel('消息', { exact: true }).inputValue(), '尚未发送的草稿');
      const mobile = await alice.page.evaluate(() => ({ width: document.documentElement.scrollWidth, viewport: innerWidth,
        height: document.documentElement.scrollHeight, viewportHeight: innerHeight,
        composer: document.querySelector('.message-composer').getBoundingClientRect().toJSON() }));
      assert.equal(mobile.width, mobile.viewport);
      assert.equal(mobile.height, mobile.viewportHeight);
      assert.ok(mobile.composer.bottom <= mobile.viewportHeight);
      const evidence = new URL('../../../../output/standalone-web-im/', import.meta.url);
      await mkdir(evidence, { recursive: true });
      await alice.page.screenshot({ path: fileURLToPath(new URL('dm-mobile.png', evidence)), fullPage: true });
      await alice.page.setViewportSize({ width: 1440, height: 900 });
      await alice.page.waitForFunction(() => !document.querySelector('.chat-sidebar').hidden && document.querySelector('.chat-header').getBoundingClientRect().width === 760);
      await alice.page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      await alice.page.screenshot({ path: fileURLToPath(new URL('dm-alice.png', evidence)), fullPage: true });
      await bob.page.screenshot({ path: fileURLToPath(new URL('dm-bob.png', evidence)), fullPage: true });
    } finally {
      await alice.context.close();
      await bob.context.close();
    }
  }, { setupRuntime: startFullWidthGateway });
});

test('should keep real private composer focus while sending consecutive texts in order', { timeout: 120_000 }, async (t) => {
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  const firstSequence = 9007199254741001n;
  const messages = ['发送按钮发出的消息', '连续消息一', '连续消息二 👋', '连续消息三'];
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const [aliceUser, bobUser] = runtime.receipt.users;
    const aliceContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    try {
      const bobContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
      try {
        const alice = await aliceContext.newPage();
        const bob = await bobContext.newPage();
        await alice.goto(webOrigin);
        await bob.goto(webOrigin);
        await signIn(alice, aliceUser);
        await signIn(bob, bobUser);
        await openPeer(alice, await ownUsername(bob), 'bob');
        await openPeer(bob, await ownUsername(alice), 'alice');

        await alice.bringToFront();
        await alice.getByRole('textbox', { name: '消息', exact: true }).fill(messages[0]);
        await alice.getByRole('button', { name: '发送', exact: true }).click();
        await alice.waitForFunction(() => document.querySelector('#message-draft')?.value === '');
        await sendConsecutiveTexts(alice, messages.slice(1));

        const positions = messages.map((_, index) => String(firstSequence + BigInt(index)));
        await bob.bringToFront();
        const bobHistory = bob.getByRole('log', { name: '聊天记录' });
        await bobHistory.getByText(messages.at(-1), { exact: true }).waitFor();
        assert.deepEqual(await bobHistory.locator('article p').allTextContents(), messages);
        assert.deepEqual(await bobHistory.locator('article').evaluateAll((rows) => rows.map((row) => row.dataset.messageSequence)), positions);
        const aliceHistory = alice.getByRole('log', { name: '聊天记录' });
        await aliceHistory.getByRole('article').filter({ hasText: messages.at(-1) }).getByText('已读', { exact: true }).waitFor();

        await alice.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
        await alice.setViewportSize({ width: 390, height: 844 });
        await alice.reload();
        await signIn(alice, aliceUser);
        await aliceHistory.getByText(messages.at(-1), { exact: true }).waitFor();
        assert.deepEqual(await aliceHistory.locator('article p').allTextContents(), messages);
        assert.deepEqual(await aliceHistory.locator('article').evaluateAll((rows) => rows.map((row) => row.dataset.messageSequence)), positions);
        t.diagnostic(JSON.stringify({ browserEngine, browserVersion: browser.version(), positions, readReceipt: true, restored: true }));
      } finally { await bobContext.close(); }
    } finally { await aliceContext.close(); }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
    setupRuntime: (options) => startFullWidthGateway(options, firstSequence) });
});

test('should_keep_a_registered_contact_discoverable_after_their_last_device_logs_out', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const alice = await login(browser,webOrigin,runtime.receipt.users[0]);
    const bob = await login(browser,webOrigin,runtime.receipt.users[1]);
    try {
      const username = await ownUsername(bob.page);
      // Establish that the registered user is visible before their last device signs out.
      await alice.page.getByRole('button',{name:'新建会话',exact:true}).click();
      await alice.page.getByRole('searchbox',{name:'搜索用户'}).fill(username);
      await alice.page.getByRole('button',{name:'搜索',exact:true}).click();
      await alice.page.getByRole('button',{name:'与 bob 聊天',exact:true}).waitFor();
      await alice.page.getByRole('button',{name:'取消',exact:true}).click();
      // when: logout unbinds the last device, but does not delete the user or app membership.
      await bob.page.getByRole('button',{name:'退出登录',exact:true}).click();
      await bob.page.getByRole('heading',{name:'登录消息'}).waitFor();
      await alice.page.getByRole('button',{name:'新建会话',exact:true}).click();
      await alice.page.getByRole('searchbox',{name:'搜索用户'}).fill(username);
      await alice.page.getByRole('button',{name:'搜索',exact:true}).click();
      const result = alice.page.getByRole('button',{name:'与 bob 聊天',exact:true});
      await result.or(alice.page.getByText('没有找到用户，请检查用户名或昵称。',{exact:true})).waitFor();
      // then
      assert.equal(await result.count(),1,'Logout must not remove an existing registered contact from the public directory');
      await result.click();
      await alice.page.getByRole('dialog').waitFor({state:'hidden'});
      await alice.page.getByLabel('消息',{exact:true}).fill('退出后发送的离线留言');
      await alice.page.getByRole('button',{name:'发送',exact:true}).click();
      await alice.page.getByRole('article',{name:'我发送的消息'}).getByText('退出后发送的离线留言',{exact:true}).waitFor();
      // The same registered identity recovers its user history with a new device session.
      await bob.page.getByLabel('账号',{exact:true}).fill(runtime.receipt.users[1].login_id);
      await bob.page.getByLabel('密码',{exact:true}).fill(runtime.receipt.users[1].password);
      await bob.page.getByRole('button',{name:'登录',exact:true}).click();
      await bob.page.getByText('已连接',{exact:true}).waitFor();
      assert.equal(await ownUsername(bob.page),username);
      await bob.page.getByRole('navigation',{name:'会话列表'}).getByRole('button',{name:/alice/}).click();
      await bob.page.getByRole('log',{name:'聊天记录'}).getByText('退出后发送的离线留言',{exact:true}).waitFor();
      assert.equal(await bob.page.getByRole('log',{name:'聊天记录'}).getByText('退出后发送的离线留言',{exact:true}).count(),1);
    } finally { await alice.context.close(); await bob.context.close(); }
  }, { setupRuntime:startLocalGatewayRuntime });
});

test('should deliver and acknowledge real private messages while another dialog profile is pending', { timeout: 120_000 }, async (t) => {
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const contexts = [];
    try {
      const pages = [];
      for (const user of runtime.receipt.users.slice(0, 3)) {
        const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
        contexts.push(context);
        const page = await context.newPage();
        await page.goto(webOrigin);
        await signIn(page, user);
        pages.push(page);
      }
      const [alice, bob, carol] = pages;
      const aliceName = await ownUsername(alice);
      await alice.setViewportSize({ width: 390, height: 844 });
      await openPeer(alice, await ownUsername(bob), 'bob');
      await openPeer(bob, aliceName, 'alice');
      await openPeer(carol, aliceName, 'alice');
      const draft = alice.getByLabel('消息', { exact: true });
      await draft.fill('目录刷新期间保留的真实草稿');
      await alice.evaluate(async (username) => {
        const manifest = await (await fetch('/SHA256SUMS')).text();
        const asset = /^[a-f0-9]{64}  (assets\/mp_sdk_wasm-[\w-]+\.js)$/m.exec(manifest)?.[1];
        if (!asset) throw new Error('The built Web SDK JavaScript must appear in the manifest');
        const { MessagingClient } = await import(`/${asset}`);
        const original = MessagingClient.prototype.getImUserProfile;
        MessagingClient.prototype.getImUserProfile = async function (userId) {
          const profile = await original.call(this, userId);
          if (profile.username === username && !window.releaseDirectoryProfile) {
            await new Promise((resolve) => { window.releaseDirectoryProfile = resolve; });
          }
          return profile;
        };
      }, await ownUsername(carol));
      await carol.getByLabel('消息', { exact: true }).fill('触发另一会话的目录读取');
      await carol.getByRole('button', { name: '发送', exact: true }).click();
      await alice.waitForFunction(() => typeof window.releaseDirectoryProfile === 'function');

      try {
        for (const text of ['目录未完成时送达的真实私聊', '目录仍未完成时送达的下一条私聊']) {
          await bob.bringToFront();
          await bob.getByLabel('消息', { exact: true }).fill(text);
          await bob.getByRole('button', { name: '发送', exact: true }).click();
          await alice.bringToFront();
          await alice.getByRole('log', { name: '聊天记录' }).getByText(text, { exact: true }).waitFor();
          await bob.getByRole('article').filter({ hasText: text }).getByText('已读', { exact: true }).waitFor();
        }
        assert.equal(await draft.inputValue(), '目录刷新期间保留的真实草稿');
      } finally {
        await alice.evaluate(() => window.releaseDirectoryProfile?.());
      }
      await alice.getByRole('button', { name: '返回会话列表' }).click();
      await alice.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: /carol/i }).waitFor();
      t.diagnostic(JSON.stringify({ browserEngine, browserVersion: browser.version(),
        messagesSeenAndReadBeforeDirectoryReturned: 2, draftRetained: true, listRecovered: true }));
    } finally { await Promise.all(contexts.map((context) => context.close())); }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
    setupRuntime: startLocalGatewayRuntime });
});

test('should refresh and clear a real open contact profile when the target becomes unavailable', { timeout: 120_000 }, async (t) => {
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const [aliceUser, bobUser] = runtime.receipt.users;
    const aliceContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const bobContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    try {
      const alice = await aliceContext.newPage();
      const bob = await bobContext.newPage();
      await Promise.all([alice.goto(webOrigin), bob.goto(webOrigin)]);
      await Promise.all([signIn(alice, aliceUser), signIn(bob, bobUser)]);
      const username = await ownUsername(bob);
      assert.match(username, /^[a-z0-9]{16}$/);
      await alice.setViewportSize({ width: 390, height: 844 });
      await openPeer(alice, username, 'bob');
      const draft = alice.getByRole('textbox', { name: '消息', exact: true });
      await draft.fill('查看联系人资料时保留的草稿');
      await alice.clock.install();
      const opener = alice.getByRole('button', { name: '联系人资料', exact: true });
      await opener.press('Enter');
      const dialog = alice.getByRole('dialog', { name: '联系人资料' });
      await dialog.getByText(username, { exact: true }).waitFor();
      const close = dialog.getByRole('button', { name: '关闭', exact: true });

      assert.equal(await additional.sql(`WITH updated AS (UPDATE mp_auth.mp_user SET nickname = '真实网关已更新昵称'
        WHERE username = '${username}' RETURNING username) SELECT username FROM updated;`), username);
      await alice.clock.fastForward(31_000);
      const renamed = dialog.getByText('真实网关已更新昵称', { exact: true });
      await renamed.waitFor({ timeout: 5_000 });
      assert.equal(await close.evaluate((button) => button === document.activeElement), true);

      assert.equal(await additional.sql(`WITH updated AS (UPDATE mp_auth.mp_user SET deleted_at = now()
        WHERE username = '${username}' RETURNING username) SELECT username FROM updated;`), username);
      await alice.clock.fastForward(31_000);
      await dialog.getByText('当前会话已不可用。', { exact: true }).waitFor({ timeout: 5_000 });
      assert.equal(await renamed.count(), 0);
      assert.equal(await dialog.getByText(username, { exact: true }).count(), 0);
      await close.press('Enter');
      await dialog.waitFor({ state: 'detached' });
      assert.equal(await opener.evaluate((button) => button === document.activeElement), true);
      assert.equal(await draft.inputValue(), '查看联系人资料时保留的草稿');
      t.diagnostic(JSON.stringify({ browserEngine, browserVersion: browser.version(), refreshedNickname: true,
        unavailableProfileCleared: true, draftAndFocusRecovered: true }));
    } finally { await Promise.all([aliceContext.close(), bobContext.close()]); }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
    setupRuntime: async (options) => ({ ...await startLocalGatewayRuntime(options), sql: options.sql }) });
});

test('should find and message the intended account when two users have the same 64-code-point nickname', { timeout: 120_000 }, async (t) => {
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  const nickname = '🧪'.repeat(60) + '同名同事';
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const contexts = [];
    const accounts = [];
    try {
      for (const user of runtime.receipt.users) {
        const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
        contexts.push(context);
        const page = await context.newPage();
        await page.goto(webOrigin);
        await signIn(page, user);
        const username = await ownUsername(page);
        assert.match(username, /^(?=.*[a-z])(?=.*[0-9])[a-z0-9]{16}$/);
        accounts.push({ page, username });
      }
      assert.equal(new Set(accounts.map(({ username }) => username)).size, 3);
      const [alice, bob, carol] = accounts;
      await openPeer(alice.page, bob.username, nickname);
      const draft = alice.page.getByLabel('消息', { exact: true });
      await draft.fill('另一个同名用户的草稿');
      const sidebar = alice.page.getByRole('searchbox', { name: '搜索会话' });
      await sidebar.fill('🧪人');
      await sidebar.press('Enter');
      assert.equal(await alice.page.getByRole('dialog').count(), 0);
      await sidebar.fill(nickname);
      await sidebar.press('Enter');
      const dialog = alice.page.getByRole('dialog', { name: '新建会话' });
      const query = dialog.getByRole('searchbox', { name: '搜索用户' });
      assert.equal(await query.inputValue(), nickname);
      const results = dialog.getByRole('button', { name: `与 ${nickname} 聊天`, exact: true });
      const recipient = results.filter({ hasText: `@${carol.username}` });
      await recipient.waitFor();
      assert.equal(await results.count(), 2);
      assert.equal(await recipient.evaluate((row) => document.getElementById(row.getAttribute('aria-describedby'))?.textContent), `@${carol.username}`);
      const searchStatus = dialog.getByRole('status', { name: '联系人搜索状态' });
      assert.equal(await searchStatus.textContent(), '找到 2 位联系人。');

      const exact = `@${carol.username.toUpperCase()}`;
      await query.fill(exact);
      await dialog.getByRole('button', { name: '搜索', exact: true }).press('Enter');
      await recipient.waitFor();
      assert.equal(await results.count(), 1);
      assert.equal(await query.inputValue(), exact);
      assert.equal(await query.evaluate((field) => field === document.activeElement), true);
      assert.equal(await searchStatus.textContent(), '找到 1 位联系人。');
      await alice.page.keyboard.press('ArrowDown');
      assert.equal(await recipient.evaluate((row) => row === document.activeElement), true);
      await alice.page.keyboard.press('Enter');
      await dialog.waitFor({ state: 'hidden' });
      assert.equal(await draft.inputValue(), '');
      const message = '按用户名确认后的同名私聊';
      await draft.fill(message);
      await draft.press('Enter');
      await carol.page.getByRole('button', { name: /alice/ }).click();
      await carol.page.getByRole('log', { name: '聊天记录' }).getByText(message, { exact: true }).waitFor();
      await alice.page.getByRole('article').filter({ hasText: message }).getByText('已读', { exact: true }).waitFor();
      assert.equal(await bob.page.getByRole('button', { name: /alice/ }).count(), 0);

      await openPeer(alice.page, bob.username, nickname);
      assert.equal(await draft.inputValue(), '另一个同名用户的草稿');
      await draft.press('Enter');
      await bob.page.getByRole('button', { name: /alice/ }).click();
      await bob.page.getByRole('log', { name: '聊天记录' }).getByText('另一个同名用户的草稿', { exact: true }).waitFor();
      await alice.page.getByRole('article').filter({ hasText: '另一个同名用户的草稿' }).getByText('已读', { exact: true }).waitFor();

      await alice.page.setViewportSize({ width: 390, height: 844 });
      await alice.page.getByRole('button', { name: '返回会话列表' }).click();
      const list = alice.page.getByRole('navigation', { name: '会话列表' });
      const matchingRows = list.getByRole('button', { name: /同名同事/ });
      assert.equal(await matchingRows.count(), 2);
      const displayedUsernames = await matchingRows.locator('.conversation-username').allTextContents();
      assert.deepEqual(displayedUsernames.sort(), [`@${bob.username}`, `@${carol.username}`].sort());
      assert.equal(await matchingRows.evaluateAll((rows) => rows.every((row) => row.scrollWidth <= row.clientWidth + 1)), true);
      await sidebar.fill(`@${carol.username.toUpperCase()}`);
      await matchingRows.first().waitFor();
      assert.equal(await matchingRows.count(), 1);
      assert.equal(await matchingRows.getByText(`@${carol.username}`, { exact: true }).count(), 1);
      assert.equal(await alice.page.getByRole('dialog').count(), 0);
      await matchingRows.press('Enter');
      const history = alice.page.getByRole('log', { name: '聊天记录' });
      await history.getByText(message, { exact: true }).waitFor();
      assert.equal(await history.getByText('另一个同名用户的草稿', { exact: true }).count(), 0);
      await alice.page.waitForURL(/\/im\/c\/conv_[a-f0-9]{64}$/);
      const address = alice.page.url();
      await alice.page.reload();
      await signIn(alice.page, runtime.receipt.users[0]);
      await history.getByText(message, { exact: true }).waitFor();
      assert.equal(alice.page.url(), address);
      assert.equal(await history.getByText('另一个同名用户的草稿', { exact: true }).count(), 0);
      t.diagnostic(JSON.stringify({ browserEngine, browserVersion: browser.version(), uniquePublicUsernames: 3,
        matchingNicknames: 2, exactUsernameResults: 1, queryFocusRetained: true, keyboardSelected: true,
        intendedRecipientDelivered: true, sameNameContactExcluded: true, readReceipt: true,
        sidebarDisambiguatedBoth: true, localUsernameFilterOpenedOriginalConversation: true, refreshKeptExactConversation: true }));
    } finally { await Promise.all(contexts.map((context) => context.close())); }
  }, { browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
    setupRuntime: async (options) => {
      const userRefs = options.runtime.receipt.users.slice(1).map(({ user_ref }) => user_ref);
      for (const userRef of userRefs) assert.match(userRef, /^[a-zA-Z0-9_]+$/);
      const changed = await options.sql(`WITH renamed AS (
        UPDATE mp_auth.mp_user SET nickname='${nickname}', revision=revision+1
        WHERE user_ref IN ('${userRefs.join("','")}') RETURNING 1
      ) SELECT count(*) FROM renamed;`);
      assert.equal(changed, '2');
      return startFullWidthGateway(options);
    } });
});

test('should_page_real_history_without_moving_the_reading_anchor_and_keep_it_when_new_messages_arrive', { timeout:180_000 }, async(t)=>{
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  await withLocalBrowserRuntime(async({browser,webOrigin,runtime,additional})=>{
    const aliceContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const bobContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    try {
      const alice = await aliceContext.newPage();
      const bob = await bobContext.newPage();
      await bob.goto(webOrigin);
      await signIn(bob, runtime.receipt.users[1]);
      const username = await ownUsername(bob);
      await bob.getByRole('button',{name:'退出登录',exact:true}).click();
      await bob.getByRole('heading',{name:'登录消息'}).waitFor();
      await alice.goto(webOrigin);
      await signIn(alice, runtime.receipt.users[0]);
      await openPeer(alice,username,'bob');
      await alice.bringToFront();
      const draft=alice.getByLabel('消息',{exact:true});
      // 55 messages cross the real 50-message page while staying inside the default 60/min send limit.
      for(let index=1;index<=55;index++){
        await draft.fill(`分页消息 ${String(index).padStart(3,'0')}`);
        await draft.press('Enter');
        await alice.waitForFunction(()=>document.querySelector('#message-draft')?.value==='');
      }
      const history=alice.getByRole('log',{name:'聊天记录'});
      await history.getByText('分页消息 055',{exact:true}).waitFor();
      await alice.locator('.composer-hint').getByText('Enter 发送 · Shift + Enter 换行',{exact:true}).waitFor();
      await alice.getByRole('navigation',{name:'会话列表'}).getByRole('button',{name:/bob/}).click();
      await history.getByText('分页消息 006',{exact:true}).waitFor();
      assert.equal(await history.getByRole('article').count(),50);
      assert.equal(await history.getByText('分页消息 001',{exact:true}).count(),0);
      await signIn(bob, runtime.receipt.users[1]);
      await bob.getByRole('navigation',{name:'会话列表'}).getByRole('button',{name:/alice/}).click();
      await alice.bringToFront();
      await alice.evaluate(async () => {
        const manifest = await (await fetch('/SHA256SUMS')).text();
        const asset = /^[a-f0-9]{64}  (assets\/mp_sdk_wasm-[\w-]+\.js)$/m.exec(manifest)?.[1];
        if (!asset) throw new Error('The built Web SDK JavaScript must appear in the manifest');
        const { MessagingClient } = await import(`/${asset}`);
        const original = MessagingClient.prototype.getHistory;
        let holdNext = true;
        // Defer returning the actual SDK page to React; other SDK calls and wire events proceed.
        MessagingClient.prototype.getHistory = async function (conversation, query) {
          const hold = holdNext && !!query.before;
          if (hold) holdNext = false;
          const result = await original.call(this, conversation, query);
          if (hold) await new Promise((resolve) => { window.releaseOlderHistory = resolve; });
          return result;
        };
      });
      await history.evaluate((log) => { log.scrollTop = 0; });
      await history.getByRole('button',{name:'加载更早消息',exact:true}).click();
      await alice.waitForFunction(() => typeof window.releaseOlderHistory === 'function', null, { timeout: 8_000 });
      assert.equal(await history.getAttribute('aria-busy'), 'true');
      const anchor = history.locator('[data-message-sequence="12"]');
      await anchor.evaluate((row) => {
        const log = row.closest('.message-list');
        log.scrollTop += row.getBoundingClientRect().top - log.getBoundingClientRect().top - 24;
      });
      const before = (await anchor.boundingBox()).y;

      await bob.getByLabel('消息',{exact:true}).fill('分页期间的真实新消息');
      await bob.getByRole('button',{name:'发送',exact:true}).click();
      await bob.locator('article[data-message-sequence="56"]').getByText('分页期间的真实新消息',{exact:true}).waitFor();
      await history.getByText('分页期间的真实新消息',{exact:true}).waitFor({state:'attached'});
      await alice.evaluate(() => window.releaseOlderHistory());
      await history.getByText('分页消息 001',{exact:true}).waitFor({state:'attached'});
      assert.equal(await history.getByRole('article').count(),56);
      assert.equal(await history.getByText('分页消息 001',{exact:true}).count(),1);
      await alice.bringToFront();
      const incoming=(await anchor.boundingBox()).y;
      assert.ok(Math.abs(incoming-before)<=2,`The older page and live update moved the reading anchor by ${incoming-before}px`);
      const evidence=new URL('../../../../output/standalone-web-im/',import.meta.url);
      await mkdir(evidence,{recursive:true});
      await alice.screenshot({path:fileURLToPath(new URL(`history-pagination-${browserEngine}.png`,evidence)),fullPage:true});
      await draft.fill('跨页阅读时的草稿');
      await alice.getByRole('button', { name: '返回最新', exact: true }).press('Enter');
      assert.equal(await history.evaluate((element) => element.scrollTop + element.clientHeight >= element.scrollHeight - 8), true);
      assert.equal(await history.getByRole('article').count(), 56);
      assert.equal(await history.getByText('分页消息 001', { exact: true }).count(), 1);
      assert.equal(await draft.inputValue(), '跨页阅读时的草稿');
      await bob.locator('article[data-message-sequence="56"]').getByText('已读',{exact:true}).waitFor();
      t.diagnostic(JSON.stringify({ browserEngine, version: browser.version(), messageCount: 56, waitingForOlderPage: true,
        liveMessageCommittedWhileWaiting: true, firstPageMessageCount: 50, anchorSequence: '12', offsetDelta: incoming - before,
        returnedToLatest: true, draftRetained: true, realReadReceipt: true }));
    } finally {await aliceContext.close();await bobContext.close();}
  },{browserEngine, staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)), setupRuntime:startLocalGatewayRuntime});
});

test('should keep real reads pending while a narrow reader scrolls back or opens a modal', { timeout: 120_000 }, async (t) => {
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  const first = 9007199254741040n;
  const conversation = 'dm:9007199254740993:9007199254740994';
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    const readerContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const senderContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const reader = await readerContext.newPage();
    const sender = await senderContext.newPage();
    const timeline = reader.getByRole('log', { name: '聊天记录' });
    /** Sends through the live Web composer and waits for the sender's committed status. */
    const send = async (text) => {
      await sender.getByLabel('消息', { exact: true }).fill(text);
      await sender.getByRole('button', { name: '发送', exact: true }).click();
      const row = sender.getByRole('article', { name: '我发送的消息' }).filter({ hasText: text.split('\n')[0] });
      await row.getByText(/^(已发送|已读)$/).waitFor();
      return row;
    };
    /** Checks the actual receiver-side cursor in PostgreSQL rather than inferring it from the local badge. */
    const readPosition = () => additional.sql(`SELECT read_inbox_max_conv_seq FROM ab_im.im_dialogs
      WHERE conversation_id='${conversation}' AND user_id=9007199254740993;`);
    try {
      await reader.setViewportSize({ width: 390, height: 844 });
      await reader.goto(webOrigin);
      await sender.goto(webOrigin);
      await signIn(reader, runtime.receipt.users[0]);
      await signIn(sender, runtime.receipt.users[1]);
      await openPeer(reader, await ownUsername(sender), 'bob');
      await openPeer(sender, await ownUsername(reader), 'alice');
      let settled;
      for (let index = 1; index <= 5; index += 1) {
        settled = await send(`预置历史 ${index}\n${'用于占据聊天区域的历史内容。\n'.repeat(9)}`);
      }
      await reader.bringToFront();
      await settled.getByText('已读', { exact: true }).waitFor();
      assert.equal(await readPosition(), String(first + 4n));

      const oldPosition = await timeline.evaluate((element) => {
        element.scrollTop = element.scrollHeight - element.clientHeight - 24;
        element.dispatchEvent(new Event('scroll'));
        return element.scrollTop;
      });
      assert.ok(oldPosition > 0, 'the setup must provide a scrollable conversation');
      const draft = reader.getByRole('textbox', { name: '消息', exact: true });
      await draft.fill('向上阅读时保留的草稿');
      const afterScroll = await send('向上阅读时到达');
      await timeline.getByText('向上阅读时到达', { exact: true }).waitFor({ state: 'attached' });
      await reader.getByRole('status', { name: '当前会话新消息', exact: true })
        .getByText('收到 1 条新消息。', { exact: true }).waitFor();
      assert.equal(await timeline.evaluate((element) => element.scrollTop), oldPosition, 'a small deliberate upward scroll must keep the reading position');
      assert.equal(await readPosition(), String(first + 4n));
      const latest = reader.getByRole('button', { name: '返回最新', exact: true });
      await reader.bringToFront();
      await latest.press('Enter');
      await latest.waitFor({ state: 'hidden' });
      assert.equal(await timeline.evaluate((element) => element === document.activeElement
        && element.scrollTop + element.clientHeight >= element.scrollHeight - 8), true);
      assert.equal(await draft.inputValue(), '向上阅读时保留的草稿');
      await afterScroll.getByText('已读', { exact: true }).waitFor();
      assert.equal(await readPosition(), String(first + 5n));

      await reader.getByRole('button', { name: '联系人资料', exact: true }).click();
      const modal = reader.getByRole('dialog', { name: '联系人资料' });
      await modal.waitFor();
      const behindModal = await send('资料弹窗打开时到达');
      await timeline.getByText('资料弹窗打开时到达', { exact: true }).waitFor({ state: 'attached' });
      // Sample the actual cursor while the modal remains open, then require a positive result on closing it.
      for (let sample = 0; sample < 6; sample += 1) {
        assert.equal(await readPosition(), String(first + 5n));
        await delay(100);
      }
      await modal.getByRole('button', { name: '关闭' }).click();
      await behindModal.getByText('已读', { exact: true }).waitFor();
      assert.equal(await readPosition(), String(first + 6n));
      t.diagnostic(JSON.stringify({ browserEngine, viewportWidth: 390, scrollBackPixels: 24, readingAnchorRetained: true,
        liveAnnouncements: 1, returnedToLatestByKeyboard: true, draftRetained: true, cursorUnchangedWithModal: true,
        realReadAfterScrollAndClose: true, finalReadSequence: String(first + 6n) }));
    } finally {
      await Promise.all([readerContext.close(), senderContext.close()]);
    }
  }, { browserEngine, setupRuntime: async (options) => ({ ...await startFullWidthGateway(options, first), sql: options.sql }) });
});
