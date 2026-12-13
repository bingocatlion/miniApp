import assert from 'node:assert/strict';
import { openPeer, ownUsername, signIn } from './browser-dm-fixture.mjs';
import { newLoopbackGatewayContext } from './browser-test-engine.mjs';

export const firstBrowserReplySequence = 9007199254741001n;

/** Sends both messages through the browser SDK and checks the persisted reply context. */
export async function checkBrowserPrivateReply({ browser, webOrigin, gatewayOrigin, users }) {
  const contexts = [];
  try {
    const pages = [];
    for (const user of users.slice(0, 2)) {
      const context = await newLoopbackGatewayContext(browser, webOrigin, gatewayOrigin);
      contexts.push(context);
      const page = await context.newPage();
      await page.goto(webOrigin);
      await signIn(page, user);
      pages.push(page);
    }
    const [alice, bob] = pages;
    await openPeer(alice, await ownUsername(bob), 'bob');
    await openPeer(bob, await ownUsername(alice), 'alice');
    const original = '浏览器端原消息';
    const reply = '浏览器端回复';
    const originalSequence = String(firstBrowserReplySequence);
    const replySequence = String(firstBrowserReplySequence + 1n);

    await alice.bringToFront();
    await alice.getByLabel('消息', { exact: true }).fill(original);
    await alice.getByRole('button', { name: '发送', exact: true }).click();
    await bob.bringToFront();
    const target = bob.getByRole('article', { name: '收到的消息' }).filter({ hasText: original });
    await target.getByRole('button', { name: '回复这条消息', exact: true }).click();
    assert.equal(await target.getAttribute('data-message-sequence'), originalSequence);
    assert.equal(await bob.getByRole('group', { name: '正在回复' }).getByText(original, { exact: true }).count(), 1);
    await bob.getByLabel('消息', { exact: true }).fill(reply);
    await bob.getByRole('button', { name: '发送', exact: true }).click();

    await alice.bringToFront();
    const received = alice.getByRole('article', { name: '收到的消息' }).filter({ hasText: reply });
    await received.getByRole('button', { name: `跳转到原消息：${original}`, exact: true }).press('Enter');
    await alice.waitForFunction((sequence) => document.activeElement?.dataset.messageSequence === sequence, originalSequence);
    assert.equal(await received.getAttribute('data-message-sequence'), replySequence);
    await bob.getByRole('article', { name: '我发送的消息' }).filter({ hasText: reply }).getByText('已读', { exact: true }).waitFor();
    return { originalSequence, replySequence, jumpedToOriginal: true, peerReadReceipt: true };
  } finally { await Promise.all(contexts.map((context) => context.close())); }
}
