import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { openPeer, ownUsername, signIn, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';

const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';

test('should open a real private conversation link for its participants and deny another account', { timeout: 120_000 }, async () => {
  const firstSequence = 9_007_199_254_741_001n;
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    assert.equal(browser.browserType().name(), browserEngine);
    const [aliceUser, bobUser, carolUser] = runtime.receipt.users;
    const aliceContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const bobContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const carolContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const alice = await aliceContext.newPage();
    const bob = await bobContext.newPage();
    const carol = await carolContext.newPage();
    const body = '会话链接恢复真实私聊';
    const canonicalConversation = 'dm:9007199254740993:9007199254740994';
    const digest = createHash('sha256').update(JSON.stringify([
      'web-im-conversation-v1', String(runtime.receipt.app_id), canonicalConversation,
    ])).digest('hex');
    const address = `${webOrigin}/im/c/conv_${digest}`;

    /** Revisits the built application directly at its conversation URL, then signs in again. */
    const openAddress = async (page, user) => {
      page.setDefaultTimeout(15_000);
      const replies = [];
      /** Collects status codes without including request bodies, cookies or credentials. */
      const record = (reply) => {
        const pathname = new URL(reply.url()).pathname;
        if (pathname.startsWith('/api/im-auth/') || pathname === '/oauth2/im:credentials') {
          const endpoint = pathname.replace(/^\/api\/im-auth\/devices\/[^/]+\/challenge$/, '/api/im-auth/devices/:device/challenge');
          replies.push([endpoint, reply.status()]);
        }
      };
      page.on('response', record);
      const response = await page.goto(address);
      assert.equal(response?.status(), 200);
      assert.match(response?.headers()['content-type'] ?? '', /^text\/html\b/);
      await page.getByRole('heading', { name: '登录消息' }).waitFor();
      assert.equal(await page.getByRole('log', { name: '聊天记录' }).count(), 0);
      try {
        await signIn(page, user);
      } catch (cause) {
        const alerts = await page.getByRole('alert').allTextContents();
        throw new Error(`Conversation link login stalled (${JSON.stringify({ replies, alerts })})`, { cause });
      } finally {
        page.off('response', record);
      }
    };

    try {
      await alice.goto(webOrigin);
      await signIn(alice, aliceUser);
      await bob.goto(webOrigin);
      await signIn(bob, bobUser);
      await alice.bringToFront();
      await openPeer(alice, await ownUsername(bob), 'bob');
      await alice.getByLabel('消息', { exact: true }).fill(body);
      await alice.getByRole('button', { name: '发送', exact: true }).click();
      const sent = alice.getByRole('article', { name: '我发送的消息' }).filter({ hasText: body });
      await sent.waitFor();
      assert.equal(await sent.getAttribute('data-message-sequence'), String(firstSequence));
      await alice.waitForURL(address);

      // Re-enter on the original account in the same browser context.
      await openAddress(alice, aliceUser);
      await sent.waitFor();
      assert.equal(await sent.getAttribute('data-message-sequence'), String(firstSequence));
      assert.equal(alice.url(), address);

      // The other participant resolves the same canonical conversation through their own account.
      await bob.bringToFront();
      await openAddress(bob, bobUser);
      const received = bob.getByRole('article', { name: '收到的消息' }).filter({ hasText: body });
      await received.waitFor();
      assert.equal(await received.getAttribute('data-message-sequence'), String(firstSequence));
      assert.equal(bob.url(), address);
      await sent.getByText('已读', { exact: true }).waitFor();

      await openAddress(carol, carolUser);
      await carol.getByRole('alert').getByText('当前账号无法打开此会话链接。', { exact: true }).waitFor();
      assert.equal(await carol.getByRole('article').count(), 0);
      assert.equal(await carol.getByText(body, { exact: true }).count(), 0);
      assert.equal(await carol.getByLabel('消息', { exact: true }).count(), 0);
    } finally {
      await Promise.all([aliceContext.close(), bobContext.close(), carolContext.close()]);
    }
  }, {
    browserEngine,
    setupRuntime: (options) => startFullWidthGateway(options, firstSequence),
    staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
  });
});

test('should load older private dialogs on a narrow screen and open their exact history after a cold login', { timeout: 120_000 }, async (t) => {
  const firstSequence = 9_007_199_254_741_001n;
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    assert.equal(browser.browserType().name(), browserEngine);
    const [aliceUser, bobUser, carolUser] = runtime.receipt.users;
    const aliceContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const bobContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    const carolContext = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
    try {
      const [alice, bob, carol] = await Promise.all([aliceContext, bobContext, carolContext].map((context) => context.newPage()));
      const aliceEvents = [];
      alice.on('console', (message) => {
        if (/^(im_peer_verified|im_wire2_connectivity|im_private_peer_unavailable|im_private_peer_lookup_failed)/.test(message.text())) aliceEvents.push(message.text());
      });
      for (const [page, user] of [[alice, aliceUser], [bob, bobUser]]) {
        page.setDefaultTimeout(18_000);
        await page.goto(webOrigin);
        await signIn(page, user);
      }
      await alice.setViewportSize({ width: 390, height: 844 });
      await alice.bringToFront();
      const rows = alice.getByRole('navigation', { name: '会话列表' });
      const more = rows.getByRole('button', { name: '加载更多会话' });
      const bobRow = rows.getByRole('button', { name: /\bbob\b/i });
      const seededRows = rows.getByRole('button', { name: /历史联系人 \d+/ });
      await more.waitFor().catch(async (cause) => {
        throw new Error(JSON.stringify({ visibleRows: await seededRows.count(), bobRows: await bobRow.count(),
          visibleAlerts: await alice.getByRole('alert').allTextContents(), verifiedLookups: aliceEvents.filter((event) => event === 'im_peer_verified').length,
          diagnostics: aliceEvents.filter((event) => event !== 'im_peer_verified') }), { cause });
      });
      assert.equal(await seededRows.count(), 49);
      assert.equal(await bobRow.count(), 0);
      await more.press('Enter');
      await bobRow.waitFor();
      assert.equal(await seededRows.count(), 51);
      assert.equal(await bobRow.count(), 1);
      assert.equal(await rows.getByRole('button', { name: /历史联系人 52/ }).count(), 0);
      assert.equal(await more.count(), 0);
      const labels = await seededRows.allTextContents();
      assert.equal(new Set(labels).size, 51);

      await bobRow.press('Enter');
      const draft = alice.getByLabel('消息', { exact: true });
      await draft.waitFor();
      const text = '从旧会话页发送的真实消息';
      await draft.fill(text);
      await alice.getByRole('button', { name: '返回会话列表' }).press('Enter');
      await bobRow.press('Enter');
      assert.equal(await draft.inputValue(), text);
      await alice.getByRole('button', { name: '发送', exact: true }).click();
      const sent = alice.getByRole('article', { name: '我发送的消息' }).filter({ hasText: text });
      await sent.waitFor();
      assert.equal(await sent.getAttribute('data-message-sequence'), String(firstSequence));
      await alice.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
      const address = alice.url();
      await bob.bringToFront();
      await openPeer(bob, await ownUsername(alice), 'alice');
      const received = bob.getByRole('article', { name: '收到的消息' }).filter({ hasText: text });
      await received.waitFor();
      assert.equal(await received.getAttribute('data-message-sequence'), String(firstSequence));
      await sent.getByText('已读', { exact: true }).waitFor();
      await alice.bringToFront();
      await alice.getByRole('button', { name: '返回会话列表' }).press('Enter');
      await rows.getByRole('button').first().and(bobRow).waitFor({ timeout: 5000 }).catch(async (cause) => {
        const labels = await rows.getByRole('button').allTextContents();
        throw new Error(JSON.stringify({ count: labels.length, first: labels[0], last: labels.at(-1),
          mainVisible: await alice.getByRole('main').isVisible(),
          diagnostics: aliceEvents.filter((event) => event !== 'im_peer_verified').slice(-15) }), { cause });
      });
      assert.equal(await seededRows.count(), 51);
      assert.equal(await more.count(), 0);

      // A third account in a new browser storage scope sees none of Alice's seeded dialogs.
      carol.setDefaultTimeout(18_000);
      await carol.goto(address);
      await signIn(carol, carolUser);
      await carol.getByRole('alert').getByText('当前账号无法打开此会话链接。', { exact: true }).waitFor();
      assert.equal(await carol.getByRole('navigation', { name: '会话列表' }).getByRole('button').count(), 0);
      assert.equal(await carol.getByText(text, { exact: true }).count(), 0);
      t.diagnostic(JSON.stringify({ browserEngine, viewport: 390, firstPage: 49, allDialogs: 52, oldestPeer: 'bob',
        unavailablePeerHidden: true, newestMovedToFirstWithoutPageLoss: true,
        sequence: String(firstSequence), draftPreserved: true, readReceipt: true, otherAccountDenied: true }));
    } finally {
      await Promise.all([aliceContext.close(), bobContext.close(), carolContext.close()]);
    }
  }, {
    browserEngine,
    setupRuntime: async (options) => {
      await seedPrivateDialogPages(options, firstSequence);
      return startFullWidthGateway(options);
    },
    staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
  });
});

test('should choose the exact same-name contact by keyboard from the narrow sidebar', { timeout: 120_000 }, async (t) => {
  const nickname = '🧪'.repeat(64);
  const searchText = ` ${nickname} `;

  /** Replays the candidate key a browser may report after compositionend. */
  const candidateKey = (input, key) => input.evaluate((element, candidate) => {
    const event = new KeyboardEvent('keydown', { key: candidate, bubbles: true, cancelable: true });
    Object.defineProperty(event, 'keyCode', { value: 229 });
    return element.dispatchEvent(event);
  }, key);

  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
    assert.equal(browser.browserType().name(), browserEngine);
    const contexts = [];
    try {
      const [alice, bob, carol] = await Promise.all(runtime.receipt.users.map(async (user) => {
        const context = await newLoopbackGatewayContext(browser, webOrigin, additional.origin);
        contexts.push(context);
        const page = await context.newPage();
        page.setDefaultTimeout(18_000);
        await page.goto(webOrigin);
        await signIn(page, user);
        return page;
      }));
      const [aliceUsername, bobUsername, carolUsername] = await Promise.all([alice, bob, carol].map(ownUsername));
      assert.notEqual(bobUsername, carolUsername);

      await alice.setViewportSize({ width: 390, height: 844 });
      await alice.bringToFront();
      const filter = alice.getByRole('searchbox', { name: '搜索会话' });
      const dialog = alice.getByRole('dialog', { name: '新建会话' });
      const query = dialog.getByRole('searchbox', { name: '搜索用户' });
      const results = dialog.getByRole('button', { name: `与 ${nickname} 聊天` });
      const bobResult = results.filter({ hasText: `@${bobUsername}` });
      const carolResult = results.filter({ hasText: `@${carolUsername}` });
      const focus = alice.locator(':focus');
      await filter.fill(searchText);
      await candidateKey(filter, 'Enter');
      assert.equal(await dialog.count(), 0);
      await filter.press('Enter');
      await bobResult.waitFor();
      await carolResult.waitFor();
      assert.equal(await results.count(), 2);
      await query.and(focus).waitFor();
      assert.equal(await candidateKey(query, 'Enter'), false);
      await candidateKey(query, 'ArrowDown');
      assert.equal(await query.and(focus).count(), 1);
      await alice.keyboard.press('ArrowDown');
      await results.first().and(focus).waitFor();
      await alice.keyboard.press('ArrowDown');
      await results.last().and(focus).waitFor();
      await alice.keyboard.press('ArrowDown');
      await query.and(focus).waitFor();
      await alice.keyboard.press('ArrowUp');
      await results.last().and(focus).waitFor();
      await alice.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden' });
      assert.equal(await filter.inputValue(), searchText);

      await filter.press('Enter');
      await carolResult.waitFor();
      await query.and(focus).waitFor();
      const targetIsLast = (await results.last().innerText()).includes(`@${carolUsername}`);
      await alice.keyboard.press(targetIsLast ? 'ArrowUp' : 'ArrowDown');
      await carolResult.and(focus).waitFor();
      await alice.keyboard.press('Enter');
      await dialog.waitFor({ state: 'hidden' });
      const message = alice.getByLabel('消息', { exact: true });
      await message.waitFor();
      const body = '键盘选中同名联系人后的真实消息';
      await message.fill(body);
      await alice.getByRole('button', { name: '发送', exact: true }).click();
      const sent = alice.getByRole('article', { name: '我发送的消息' }).filter({ hasText: body });
      await sent.waitFor();
      await alice.waitForURL(/\/im\/c\/conv_[0-9a-f]{64}$/);
      const address = alice.url();
      const sequence = await sent.getAttribute('data-message-sequence');
      assert.match(sequence ?? '', /^[1-9]\d*$/);
      await alice.getByRole('button', { name: '返回会话列表' }).press('Enter');
      assert.equal(await filter.inputValue(), '');

      await carol.bringToFront();
      await openPeer(carol, aliceUsername, 'alice');
      const received = carol.getByRole('article', { name: '收到的消息' }).filter({ hasText: body });
      await received.waitFor();
      assert.equal(await received.getAttribute('data-message-sequence'), sequence);
      await carol.waitForURL(address);
      await alice.bringToFront();
      await alice.getByRole('navigation', { name: '会话列表' }).getByRole('button', { name: new RegExp(nickname) }).press('Enter');
      await sent.getByText('已读', { exact: true }).waitFor();

      await bob.bringToFront();
      await bob.goto(address);
      await signIn(bob, runtime.receipt.users[1]);
      await bob.getByRole('alert').getByText('当前账号无法打开此会话链接。', { exact: true }).waitFor();
      assert.equal(await bob.getByText(body, { exact: true }).count(), 0);

      await alice.bringToFront();
      const preservedDraft = '同名结果失权时保留的草稿';
      await message.fill(preservedDraft);
      await alice.getByRole('button', { name: '返回会话列表' }).press('Enter');
      await filter.fill(searchText);
      await filter.press('Enter');
      await bobResult.waitFor();
      await carolResult.waitFor();
      assert.match(bobUsername, /^[a-z0-9]{16}$/);
      assert.equal(await additional.sql(`WITH retired AS (UPDATE mp_auth.mp_user SET deleted_at = now()
        WHERE username = '${bobUsername}' RETURNING username) SELECT username FROM retired;`), bobUsername);
      await bobResult.press('Enter');
      await dialog.getByRole('alert').getByText('当前联系人已不可访问。', { exact: true }).waitFor();
      assert.equal(await bobResult.count(), 0);
      assert.equal(await carolResult.count(), 1);
      assert.equal(await query.inputValue(), searchText.trim());
      await query.and(focus).waitFor();
      await alice.keyboard.press('ArrowDown');
      await carolResult.and(focus).waitFor();
      await alice.keyboard.press('Enter');
      await dialog.waitFor({ state: 'hidden' });
      await alice.waitForURL(address);
      assert.equal(await message.inputValue(), preservedDraft);
      t.diagnostic(JSON.stringify({ browserEngine, viewport: 390, sameNameResults: 2,
        nicknameCodePoints: Array.from(nickname).length, surroundingWhitespaceTrimmed: true,
        imeCandidateEnterIgnored: true, imeCandidateArrowPreservedFocus: true,
        arrowNavigation: true, cancelPreservedFilter: true, openClearedFilter: true,
        exactRecipientDelivered: true, readReceipt: true, otherAccountDenied: true,
        unavailableSearchRowRemoved: true, queryFocusRecovered: true, preservedDraft: true }));
    } finally {
      await Promise.all(contexts.map((context) => context.close()));
    }
  }, {
    browserEngine,
    setupRuntime: async (options) => {
      const matchingRefs = options.runtime.receipt.users.slice(1).map(({ user_ref: userRef }) => {
        assert.match(userRef, /^[a-zA-Z0-9_]+$/);
        return `'${userRef}'`;
      });
      await options.sql(`UPDATE mp_auth.mp_user SET nickname = '${nickname}' WHERE user_ref IN (${matchingRefs.join(', ')});`);
      return { ...await startFullWidthGateway(options), sql: options.sql };
    },
    staticWebDirectory: fileURLToPath(new URL('../dist', import.meta.url)),
  });
});

/** Seeds one older real peer and one inaccessible historical peer in the isolated fixture database. */
async function seedPrivateDialogPages({ runtime, sql }, firstSequence) {
  const appId = BigInt(runtime.receipt.app_id);
  const aliceId = 9_007_199_254_740_993n;
  const bobId = 9_007_199_254_740_994n;
  const fixtureBase = 9_007_199_254_742_000n;
  await sql(`
    WITH app AS (
      SELECT tenant_id, ab_app_id FROM ab_im.tenant_app_id_mappings WHERE app_id = ${appId}
    ), accounts AS (
      INSERT INTO mp_auth.mp_user (tenant_id, user_ref, source, host_app_id, nickname, state)
      SELECT tenant_id, 'page_contact_' || n, 'native', ab_app_id, '历史联系人 ' || lpad(n::text, 2, '0'),
        CASE WHEN n = 52 THEN 'banned' ELSE 'active' END
      FROM app CROSS JOIN generate_series(1, 52) AS n
      RETURNING id, tenant_id, host_app_id, user_ref
    ), memberships AS (
      INSERT INTO mp_auth.native_user_host (tenant_id, host_app_id, user_id)
      SELECT tenant_id, host_app_id, id FROM accounts
      RETURNING user_id
    )
    INSERT INTO mp_im.user_map (mp_user_id, tenant_id, im_user_id)
    SELECT id, tenant_id, ${fixtureBase} + split_part(user_ref, '_', 3)::bigint FROM accounts JOIN memberships ON user_id = id;

    WITH peers AS (
      SELECT ${fixtureBase} + n AS id, 1::bigint AS next_seq, n AS sort_order FROM generate_series(1, 52) AS n
      UNION ALL SELECT ${bobId}, ${firstSequence}, 0
    ), conversations AS (
      INSERT INTO ab_im.im_conversations (tenant_id, app_id, conversation_id, kind, user_lo, user_hi, next_conv_seq, top_date)
      SELECT app.tenant_id, app.app_id, 'dm:${aliceId}:' || peers.id, 1, ${aliceId}, peers.id, peers.next_seq,
        TIMESTAMPTZ '2020-01-01 00:00:00+00' + peers.sort_order * INTERVAL '1 second'
      FROM ab_im.tenant_app_id_mappings app JOIN peers ON app.app_id = ${appId}
      RETURNING tenant_id, app_id, conversation_id, user_hi
    )
    INSERT INTO ab_im.im_dialogs (tenant_id, app_id, user_id, conversation_id, sort_date)
    SELECT tenant_id, app_id, ${aliceId}, conversation_id, TIMESTAMPTZ '2020-01-01 00:00:00+00' + peers.sort_order * INTERVAL '1 second'
    FROM conversations JOIN peers ON user_hi = peers.id;
  `);
}
