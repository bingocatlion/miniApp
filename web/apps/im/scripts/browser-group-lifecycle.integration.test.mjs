import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { ownUsername, signIn, startFullWidthGateway } from './browser-dm-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { confirmMemberAction, createGroup, groupMember, inviteGroupMember, openGroup, openGroupMembers } from './browser-group-fixture.mjs';
import { requireBrowserGroupSdkExports } from './browser-sdk-requirements.mjs';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { withDockerBrowserRuntime } from './docker-browser-fixture.mjs';

const setFullWidthGroupSequence = "SELECT setval('ab_im.chats_id_seq',9007199254740993,false);";

test('should create and manage a real browser group and recover only authorized history', { timeout: 180_000 }, async (t) => {
  requireBrowserGroupSdkExports();
  const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
  /** Runs the same browser and persistence checks against either real stack. */
  async function exercise({ browser, webOrigin, users, gatewayOrigin, sql, build }) {
    assert.equal(browser.browserType().name(), browserEngine);
    const contexts = [];
    assert.equal(users.length, 3);
    let carol;
    /** Signs an account in with its isolated browser storage, including after a closed tab. */
    async function logIn(context, index, address = webOrigin) {
      const page = await context.newPage();
      page.setDefaultTimeout(18_000);
      if (index === 2) await page.setViewportSize({ width: 390, height: 844 });
      await page.goto(address);
      await signIn(page, users[index]);
      return page;
    }
    try {
      for (const _ of users) contexts.push(await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin));
      const alice = await logIn(contexts[0], 0);
      const bob = await logIn(contexts[1], 1);
      carol = await logIn(contexts[2], 2);
      const bobName = await ownUsername(bob);
      const carolName = await ownUsername(carol);
      const initialTitle = '独立浏览器群聊验收';
      const title = '独立浏览器群聊已改名';
      const about = '由真实群主更新的简介';

      await alice.bringToFront();
      await createGroup(alice, initialTitle, bobName);
      const aliceMembers = await openGroupMembers(alice);
      await inviteGroupMember(aliceMembers, carolName);
      await openGroup(bob, initialTitle);
      await openGroup(carol, initialTitle);
      const bobMembers = await openGroupMembers(bob);
      await groupMember(bobMembers, bobName).getByText('成员', { exact: true }).waitFor();
      assert.equal(await bobMembers.getByRole('button', { name: /^(邀请成员|移除 |设为管理员 |编辑群)/ }).count(), 0);
      for (const [action, role] of [[/^设为管理员 /, '管理员'], [/^取消管理员 /, '成员']]) {
        await groupMember(aliceMembers, bobName).getByRole('button', { name: action }).click();
        await confirmMemberAction(aliceMembers, bobName);
        await groupMember(bobMembers, bobName).getByText(role, { exact: true }).waitFor();
      }

      await editGroupField(aliceMembers, '群名称', title);
      await bobMembers.getByText(`${title} · 3 人`, { exact: true }).waitFor();
      await editGroupField(aliceMembers, '群简介', about);
      await bobMembers.getByText(about, { exact: true }).waitFor();
      await bobMembers.getByRole('button', { name: '关闭', exact: true }).click();
      await aliceMembers.getByRole('button', { name: '关闭', exact: true }).click();
      await carol.getByRole('heading', { name: title, exact: true }).waitFor();

      const original = '三端在线群消息';
      const reply = '浏览器直接回复群消息';
      const offline = ['断线期间的群消息一', '断线期间的群消息二'];
      const gap = '被移除期间的新消息';
      const rejoined = '再次加入后的新消息';
      const originalSequence = await sendGroupText(alice, original);
      await committedMessage(carol, original).locator('.message-author').getByText('alice', { exact: true }).waitFor();
      await bob.bringToFront();
      await committedMessage(bob, original).getByRole('button', { name: '回复这条消息', exact: true }).click();
      await bob.getByRole('group', { name: '正在回复' }).getByText(original, { exact: true }).waitFor();
      const replySequence = await sendGroupText(bob, reply);
      await alice.bringToFront();
      await committedMessage(alice, reply).locator('.message-author').getByText('bob', { exact: true }).waitFor();
      await committedMessage(alice, reply).getByRole('button', { name: `跳转到原消息：${original}`, exact: true }).press('Enter');
      await alice.waitForFunction((sequence) => document.activeElement?.dataset.messageSequence === sequence, originalSequence);

      const group = await sql("SELECT id::text || '|' || app_id::text FROM ab_im.chats;");
      assert.match(group, /^[1-9]\d*\|[1-9]\d*$/);
      const [groupId, appId] = group.split('|');
      assert.ok(BigInt(groupId) > BigInt(Number.MAX_SAFE_INTEGER));
      const token = createHash('sha256').update(JSON.stringify([
        'web-im-conversation-v1', appId, `chat:${groupId}`,
      ])).digest('hex');
      const address = `${webOrigin}/im/c/conv_${token}`;
      await alice.waitForURL(address);

      await carol.close();
      const offlineSequences = [];
      for (const text of offline) {
        offlineSequences.push(await sendGroupText(alice, text));
        await committedMessage(bob, text).waitFor();
      }
      const beforeRemoval = [original, reply, ...offline];
      const beforeRemovalSequences = [originalSequence, replySequence, ...offlineSequences];
      carol = await logIn(contexts[2], 2, address);
      assert.equal(await ownUsername(carol), carolName);
      await verifyGroupHistory(carol, beforeRemoval, beforeRemovalSequences);

      const carolMembers = await openGroupMembers(carol);
      const ownerRoster = await openGroupMembers(alice);
      await groupMember(ownerRoster, carolName).getByRole('button', { name: /^移除 / }).click();
      await confirmMemberAction(ownerRoster, carolName);
      await groupMember(ownerRoster, carolName).waitFor({ state: 'detached' });
      await carolMembers.waitFor({ state: 'detached' });
      await carol.getByRole('textbox', { name: '消息', exact: true }).waitFor({ state: 'hidden' });
      await ownerRoster.getByRole('button', { name: '关闭', exact: true }).click();
      const hiddenSequence = await sendGroupText(alice, gap);
      await committedMessage(bob, gap).waitFor();

      await carol.close();
      carol = await logIn(contexts[2], 2, address);
      await carol.getByRole('alert').getByText('当前账号无法打开此会话链接。', { exact: true }).waitFor();
      assert.equal(await carol.getByRole('log', { name: '聊天记录' }).count(), 0);
      assert.equal(await carol.getByRole('textbox', { name: '消息', exact: true }).count(), 0);
      const inviting = await openGroupMembers(alice);
      await inviteGroupMember(inviting, carolName);
      await inviting.getByRole('button', { name: '关闭', exact: true }).click();
      await openGroup(carol, title);
      const afterRejoin = await sendGroupText(carol, rejoined);
      await committedMessage(alice, rejoined).waitFor();
      await verifyGroupHistory(carol, [...beforeRemoval, rejoined], [...beforeRemovalSequences, afterRejoin]);
      await verifyGroupHistory(bob, [...beforeRemoval, gap, rejoined], [...beforeRemovalSequences, hiddenSequence, afterRejoin]);

      const committed = await sql(`SELECT
        (SELECT count(*) FROM ab_im.group_create_requests WHERE group_id=${groupId}),
        (SELECT count(*) FROM ab_im.group_member_requests WHERE group_id=${groupId}),
        (SELECT count(*) FROM ab_im.chat_participants WHERE chat_id=${groupId}),
        (SELECT count(*) FROM ab_im.im_messages WHERE conversation_id='chat:${groupId}');`);
      assert.equal(committed, '1|5|3|6');
      t.diagnostic(JSON.stringify({ ...build, browserEngine, groupId, groupCreates: 1, groupMemberOperations: 5,
        finalMembers: 3, committedMessages: 6, removedLinkDenied: true, removedTimelineClosed: true,
        rejoinedHistory: [...beforeRemovalSequences, afterRejoin], hiddenSequence, replySequence }));
    } finally {
      await Promise.all(contexts.map((context) => context.close()));
    }
  }
  if (process.env.IM_VERIFY_DOCKER_CONTENT === '1') {
    await withDockerBrowserRuntime(browserEngine, async (fixture) => {
      await fixture.sql(setFullWidthGroupSequence);
      await exercise(fixture);
    });
  } else {
    await withLocalBrowserRuntime(({ browser, webOrigin, runtime, additional }) =>
      exercise({ browser, webOrigin, users: runtime.receipt.users, gatewayOrigin: additional.origin, sql: additional.sql }), {
      browserEngine,
      setupRuntime: async (options) => {
        await options.sql(setFullWidthGroupSequence);
        return { ...await startFullWidthGateway(options), sql: options.sql };
      },
    });
  }
});

/** Saves one group field through the visible editor. */
async function editGroupField(dialog, field, value) {
  await dialog.getByRole('button', { name: `编辑${field}`, exact: true }).click();
  await dialog.getByRole('textbox', { name: field, exact: true }).fill(value);
  const save = dialog.getByRole('button', { name: `保存${field}`, exact: true });
  await save.click();
  await save.waitFor({ state: 'detached' });
}

/** Selects the canonical message row by its own body, excluding quote previews and pending writes. */
function committedMessage(page, text) {
  return page.getByRole('log', { name: '聊天记录' }).locator('article[data-message-sequence]').filter({
    has: page.getByText(text, { exact: true }).and(page.locator('.message-bubble > p')),
  });
}

/** Sends a browser message and returns the lossless position confirmed in the timeline. */
async function sendGroupText(page, text) {
  await page.bringToFront();
  await page.getByRole('textbox', { name: '消息', exact: true }).fill(text);
  await page.getByRole('button', { name: '发送', exact: true }).click();
  const message = committedMessage(page, text);
  await message.waitFor();
  const sequence = await message.getAttribute('data-message-sequence');
  assert.match(sequence ?? '', /^[1-9]\d*$/);
  return sequence;
}

/** Checks the rebuilt recipient timeline for exact order, positions and no duplicate rows. */
async function verifyGroupHistory(page, texts, sequences) {
  for (const text of texts) await committedMessage(page, text).waitFor();
  const articles = page.getByRole('log', { name: '聊天记录' }).locator('article[data-message-sequence]');
  const positions = await articles.evaluateAll((rows) => rows.map((row) => row.dataset.messageSequence));
  const bodies = await articles.locator(':scope > p').allTextContents();
  assert.deepEqual(positions, sequences);
  assert.deepEqual(bodies, texts);
}
