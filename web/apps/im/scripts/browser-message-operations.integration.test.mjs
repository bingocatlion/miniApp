import assert from 'node:assert/strict';
import { test } from 'node:test';
import { openPeer, ownUsername, signIn } from './browser-dm-fixture.mjs';
import { requireBrowserMessageOperationSdkExports } from './browser-sdk-requirements.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';
import { withDockerBrowserRuntime } from './docker-browser-fixture.mjs';

const browserEngine = process.env.MP_BROWSER_ENGINE ?? 'chromium';
const firstPrivateSequence = '9007199254741001';
const privateConversation = 'dm:9007199254740993:9007199254740994';
const forwardConversation = 'dm:9007199254740993:9007199254740995';
const original = '浏览器操作验收原消息';
const revised = '权威编辑后的检索关键词';
const destinationSeed = '建立可持久化的转发目标会话';

/** Finds the message itself, excluding quoted text and pending rows. */
function committed(page, body) {
  return page.getByRole('log', { name: '聊天记录' }).locator('article[data-message-sequence]').filter({
    has: page.getByText(body, { exact: true }).and(page.locator('.message-bubble > p')),
  });
}

/** Resolves the same server-confirmed message after realtime replacement or reload. */
function rowAt(page, sequence) {
  assert.match(sequence, /^[1-9]\d*$/);
  return page.getByRole('log', { name: '聊天记录' }).locator(`article[data-message-sequence="${sequence}"]`);
}

/** Sends the current draft through the visible composer and waits for server confirmation. */
async function submitText(page, text) {
  await page.getByRole('button', { name: '发送', exact: true }).click();
  const row = committed(page, text);
  await row.waitFor();
  return row.getAttribute('data-message-sequence');
}

/** Opens a committed message through server-side search and verifies its position. */
async function searchForRevision(page, sequence) {
  await page.getByRole('button', { name: '搜索消息', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '搜索消息', exact: true });
  await dialog.getByRole('searchbox', { name: '搜索此会话' }).fill('检索关键词');
  await dialog.getByRole('button', { name: '搜索', exact: true }).click();
  const result = dialog.getByRole('list', { name: '消息搜索结果' }).getByRole('button').filter({ hasText: revised });
  await result.press('Enter');
  await dialog.waitFor({ state: 'hidden' });
  await page.waitForFunction((expected) => document.activeElement?.dataset.messageSequence === expected, sequence);
}

/** Confirms owner-only dialog changes before and after opening persisted history. */
async function verifyDialogState({ bob, alice, bobAccount, privateAddress, sql, sequence }) {
  await bob.bringToFront();
  await bob.getByRole('button', { name: '置顶会话', exact: true }).press('Enter');
  await bob.getByRole('button', { name: '取消置顶', exact: true }).waitFor();
  await bob.getByRole('button', { name: '标为未读', exact: true }).press('Enter');
  await bob.getByRole('button', { name: '取消未读标记', exact: true }).waitFor();
  const marks = () => sql(`SELECT
    (SELECT count(*) FROM ab_im.im_dialogs WHERE conversation_id='${privateConversation}' AND pinned_order IS NOT NULL),
    (SELECT count(*) FROM ab_im.im_dialogs WHERE conversation_id='${privateConversation}'
      AND user_id=9007199254740994 AND pinned_order IS NOT NULL AND unread_count=0),
    (SELECT count(*) FROM ab_im.dialog_unread_marks WHERE unread),
    (SELECT count(*) FROM ab_im.dialog_unread_marks WHERE owner_user_id=9007199254740994 AND unread);`);
  assert.equal(await marks(), '1|1|1|1');
  await alice.getByRole('button', { name: '置顶会话', exact: true }).waitFor();
  await alice.getByRole('button', { name: '标为未读', exact: true }).waitFor();

  assert.equal(bob.url(), privateAddress);
  await bob.reload();
  await signIn(bob, bobAccount);
  await rowAt(bob, sequence).getByText('消息已撤回', { exact: true }).waitFor();
  const unpin = bob.getByRole('button', { name: '取消置顶', exact: true });
  const clearUnread = bob.getByRole('button', { name: '取消未读标记', exact: true });
  await unpin.waitFor();
  await clearUnread.waitFor();
  assert.equal(await marks(), '1|1|1|1');
  await unpin.click();
  await bob.getByRole('button', { name: '置顶会话', exact: true }).waitFor();
  await clearUnread.click();
  await bob.getByRole('button', { name: '标为未读', exact: true }).waitFor();
  assert.equal(await marks(), '0|0|0|0');
}

test('should confirm browser message and conversation operations through Wire2 in a fresh Docker stack', { timeout: 210_000 }, async (t) => {
  requireBrowserMessageOperationSdkExports();
  await withDockerBrowserRuntime(browserEngine, async ({ browser, webOrigin, users, gatewayOrigin, sql, build }) => {
    assert.equal(browser.browserType().name(), browserEngine);
    const contexts = [];
    try {
      const pages = [];
      for (const user of users) {
        const context = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
        contexts.push(context);
        const page = await context.newPage();
        page.setDefaultTimeout(14_000);
        await page.goto(webOrigin);
        await signIn(page, user);
        pages.push(page);
      }
      const [alice, bob, carol] = pages;
      const [aliceName, bobName, carolName] = await Promise.all(pages.map(ownUsername));
      await openPeer(alice, carolName, 'carol');
      await openPeer(carol, aliceName, 'alice');
      await alice.getByRole('textbox', { name: '消息', exact: true }).fill(destinationSeed);
      await submitText(alice, destinationSeed);
      await committed(carol, destinationSeed).waitFor();

      await openPeer(alice, bobName, 'bob');
      await openPeer(bob, aliceName, 'alice');
      await alice.bringToFront();
      const aliceDraft = alice.getByRole('textbox', { name: '消息', exact: true });
      const typing = bob.getByText('正在输入…', { exact: true });
      await aliceDraft.fill(original);
      await typing.waitFor();
      assert.equal(await sql(`SELECT next_conv_seq FROM ab_im.im_conversations
        WHERE conversation_id='${privateConversation}';`), firstPrivateSequence);
      const sequence = await submitText(alice, original);
      assert.equal(sequence, firstPrivateSequence);
      await committed(bob, original).waitFor();
      await typing.waitFor({ state: 'hidden' });
      await rowAt(alice, sequence).getByText('已读', { exact: true }).waitFor();
      await bob.waitForURL(/\/im\/c\/conv_[a-f0-9]{64}$/);
      const privateAddress = bob.url();

      await aliceDraft.fill('后续普通草稿保持独立');
      await rowAt(alice, sequence).getByRole('button', { name: '编辑这条消息', exact: true }).press('Enter');
      await alice.getByRole('textbox', { name: '编辑消息正文' }).fill(revised);
      await alice.getByRole('button', { name: '保存修改', exact: true }).click();
      await rowAt(bob, sequence).getByText(revised, { exact: true }).waitFor();
      await rowAt(bob, sequence).getByText('已编辑', { exact: true }).waitFor();
      assert.equal(await sql(`SELECT count(*) FROM ab_im.im_messages WHERE conversation_id='${privateConversation}'
        AND conv_seq=${sequence} AND edit_revision=1;`), '1');
      assert.equal(await aliceDraft.inputValue(), '后续普通草稿保持独立');

      await bob.bringToFront();
      await searchForRevision(bob, sequence);
      const bobRow = rowAt(bob, sequence);
      await bobRow.getByRole('button', { name: '回应这条消息', exact: true }).press('Enter');
      await bobRow.getByRole('group', { name: '选择回应表情' }).getByRole('button', { name: '添加回应 👍', exact: true }).press('Enter');
      await rowAt(alice, sequence).getByRole('button', { name: '添加回应 👍，1 人', exact: true }).waitFor();
      const reactionCount = () => sql(`SELECT count(*) FROM ab_im.im_message_reactions
        WHERE conversation_id='${privateConversation}' AND conv_seq=${sequence} AND user_id=9007199254740994;`);
      assert.equal(await reactionCount(), '1');
      await bobRow.getByRole('button', { name: '移除回应 👍，1 人', exact: true }).click();
      await rowAt(alice, sequence).getByRole('button', { name: '添加回应 👍，1 人', exact: true }).waitFor({ state: 'detached' });
      assert.equal(await reactionCount(), '0');

      await alice.bringToFront();
      const aliceRow = rowAt(alice, sequence);
      await aliceRow.getByRole('button', { name: '转发这条消息', exact: true }).click();
      const forward = alice.getByRole('dialog', { name: '转发消息', exact: true });
      await forward.getByRole('searchbox', { name: '筛选转发目标' }).fill(`@${carolName}`);
      await forward.getByRole('checkbox', { name: '隐藏原作者' }).check();
      await forward.getByRole('button', { name: `转发到 carol，@${carolName}`, exact: true }).press('Enter');
      await forward.waitFor({ state: 'hidden' });
      await committed(carol, revised).waitFor();
      assert.equal(await committed(carol, revised).getByText(/^转发自 /).count(), 0);
      assert.equal(await sql(`SELECT count(*) FROM ab_im.im_messages WHERE conversation_id='${forwardConversation}';`), '2');
      assert.equal(await aliceDraft.inputValue(), '后续普通草稿保持独立');

      await aliceRow.getByRole('button', { name: '撤回这条消息', exact: true }).click();
      await alice.getByRole('dialog', { name: '撤回消息' }).getByRole('button', { name: '确认撤回', exact: true }).click();
      await aliceRow.getByText('消息已撤回', { exact: true }).waitFor();
      await bobRow.getByText('消息已撤回', { exact: true }).waitFor();
      assert.equal(await bobRow.getByText(revised, { exact: true }).count(), 0);
      assert.equal(await sql(`SELECT count(*) FROM ab_im.im_messages WHERE conversation_id='${privateConversation}'
        AND conv_seq=${sequence} AND retracted_at_conv_seq > conv_seq;`), '1');

      await verifyDialogState({ bob, alice, bobAccount: users[1], privateAddress, sql, sequence });
      await carol.goto(privateAddress);
      await signIn(carol, users[2]);
      await carol.getByRole('alert').getByText('当前账号无法打开此会话链接。', { exact: true }).waitFor();
      assert.equal(await carol.getByRole('article').count(), 0);
      t.diagnostic(JSON.stringify({ ...build, browserEngine, originalSequence: sequence,
        typingDidNotAllocateSequence: true, editAndSearchPreservedPosition: true, reactionsAddedAndRemoved: true,
        forwardedWithAuthorHidden: true, withdrawnOnBothClients: true, ownerDialogFlagsSurvivedReload: true,
        unauthorizedPrivateHistoryDenied: true }));
    } finally {
      await Promise.all(contexts.map((context) => context.close()));
    }
  }, { firstPrivateSequence });
});
