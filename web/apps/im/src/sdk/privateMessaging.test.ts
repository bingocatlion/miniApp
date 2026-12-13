import { expect, it, vi } from 'vitest';
import { createPrivateMessagingPort } from './privateMessaging';

/** Holds an SDK response until the test delivers it. */
function deferredRead() {
  let resolve!: (value: unknown) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<unknown>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}

it('should distinguish an unavailable private peer from an unrelated lookup error', async () => {
  const transportFailure = { kind: 'CoreError', message: 'API error: 503 - RPC error: 503 - gateway unavailable' };
  const client = { set_update_listener: vi.fn(), getImUserProfile: vi.fn()
    .mockRejectedValueOnce({ kind: 'CoreError', message: 'API error: 404 - RPC error: 404 - user not found' })
    .mockRejectedValueOnce(transportFailure) };
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0],
    client as unknown as Parameters<typeof createPrivateMessagingPort>[1], () => false);
  await expect(port.verifyPeer('42')).rejects.toMatchObject({ name: 'PrivatePeerUnavailableError' });
  await expect(port.verifyPeer('43')).rejects.toBe(transportFailure);
});

it('should repeat held directory and history reads on the confirmed replacement', async () => {
  type Client = Parameters<typeof createPrivateMessagingPort>[1];
  const staleDirectory = deferredRead();
  const staleProfile = deferredRead();
  const staleHistory = deferredRead();
  const staleGroup = deferredRead();
  const old = { set_update_listener: vi.fn(), searchImUsers: vi.fn(() => staleDirectory.promise),
    getImUserProfile: vi.fn(() => staleProfile.promise), getHistory: vi.fn(() => staleHistory.promise),
    getCurrentBasicGroup: vi.fn(() => staleGroup.promise), getConfirmedImScope: vi.fn() };
  const peer = { userId: '42', displayName: '当前联系人', username: 'bob0000000000042' };
  const group = { groupId: '77', title: '当前群聊' };
  const current = { set_update_listener: vi.fn(), searchImUsers: vi.fn().mockResolvedValue([peer]),
    getImUserProfile: vi.fn().mockResolvedValue(peer), getHistory: vi.fn().mockResolvedValue({ topConvSeq: '9', messages: [] }),
    getCurrentBasicGroup: vi.fn().mockResolvedValue({ ...group, appId: '901', callerId: '41' }),
    getConfirmedImScope: vi.fn().mockResolvedValue({ appId: '901', userId: '41', deviceRef: 'device' }) };
  const channel = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], old as unknown as Client, () => false);
  const directory = channel.port.searchUsers(peer.username);
  const profile = channel.port.verifyPeer(peer.userId);
  const history = channel.port.getHistory('dm:41:42', { limit: 50 });
  const groupProfile = channel.port.verifyGroup?.(group.groupId);
  const completed = Promise.all([directory, profile, history, groupProfile]);
  void completed.catch(() => {});
  channel.replaceClient(current as unknown as Client);

  try {
    await vi.waitFor(() => expect(current.getImUserProfile).toHaveBeenCalledExactlyOnceWith('42'));
    await expect(completed).resolves.toEqual([[peer], peer, { topSequence: '9', messages: [] }, group]);
    expect(current.searchImUsers).toHaveBeenCalledExactlyOnceWith(peer.username, 20);
    expect(current.getHistory).toHaveBeenCalledExactlyOnceWith('dm:41:42', { limit: 50 });
    expect(current.getCurrentBasicGroup).toHaveBeenCalledExactlyOnceWith(group.groupId);
  } finally {
    staleDirectory.resolve([]);
    staleProfile.reject({ kind: 'CoreError', message: 'API error: 404 - user not found' });
    staleHistory.resolve({ topConvSeq: '3', messages: [] });
    staleGroup.resolve({ ...group, title: '旧群名' });
    await completed.catch(() => {});
  }
  expect(old.getConfirmedImScope).not.toHaveBeenCalled();
});

it('should reissue the same private read position once when a confirmed replacement supersedes a held receipt', async () => {
  type Client = Parameters<typeof createPrivateMessagingPort>[1];
  const retiredReceipt = deferredRead();
  const currentReceipt = deferredRead();
  const old = { set_update_listener: vi.fn(), markRead: vi.fn(() => retiredReceipt.promise) };
  const current = { set_update_listener: vi.fn(), markRead: vi.fn(() => currentReceipt.promise) };
  const channel = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0],
    old as unknown as Client, () => false);
  const conversation = 'dm:41:42';
  const position = '9007199254740994';
  const settled = vi.fn();
  const pending = channel.port.markRead(conversation, position).then(settled);
  void pending.catch(() => {});
  channel.replaceClient(current as unknown as Client);

  try {
    await vi.waitFor(() => expect(current.markRead).toHaveBeenCalledExactlyOnceWith(conversation, position));
    retiredReceipt.reject(new Error('retired transport failed'));
    await Promise.resolve();
    expect(settled).not.toHaveBeenCalled();
    currentReceipt.resolve({ pts: '9007199254740997', ptsCount: 0 });
    await pending;
    expect(settled).toHaveBeenCalledTimes(1);
    expect(old.markRead).toHaveBeenCalledExactlyOnceWith(conversation, position);
  } finally {
    retiredReceipt.resolve({ pts: '9007199254740997', ptsCount: 1 });
    currentReceipt.resolve({ pts: '9007199254740997', ptsCount: 0 });
    await pending.catch(() => {});
    channel.release();
  }
});

it('should project only incoming message notices with lossless SDK identifiers', () => {
  // given
  type Client = Parameters<typeof createPrivateMessagingPort>[1];
  const client = { set_update_listener: vi.fn() };
  const { port, replaceClient, release } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0],
    client as unknown as Client, () => false);
  const record = vi.fn();
  port.subscribeIncoming?.(record);
  const receive = client.set_update_listener.mock.calls[0][0];
  const json = '{"kind":"new_message","message":{"app_id":901,"peer_type":1,"from_id_type":1,'
    + '"peer_id":9007199254740993,"from_id":9007199254740993,"message_id":9007199254740997,'
    + '"is_outgoing":false,"date":1796360400,"message_text":"private body"}}';

  // when
  receive({ kind: 'new_message', payloadJson: json });
  receive({ kind: 'new_message', payloadJson: json.replace('"is_outgoing":false', '"is_outgoing":true') });
  receive({ kind: 'new_message', payloadJson: json.replace('"is_outgoing":false', '"is_outgoing":false,"is_silent":true') });
  receive({ kind: 'message_edited', payloadJson: json });
  const replacement = { set_update_listener: vi.fn() };
  replaceClient(replacement as unknown as Client);
  receive({ kind: 'new_message', payloadJson: json });
  release();
  replacement.set_update_listener.mock.calls[0][0]({ kind: 'new_message', payloadJson: json });

  // then
  expect(record).toHaveBeenCalledExactlyOnceWith({ kind: 'private', id: '9007199254740993', appId: '901',
    authorId: '9007199254740993', sequence: '9007199254740997', sentAt: 1796360400000 });
});

it('should preserve the SDK edit marker together with the exact message coordinates', async () => {
  const conversation = 'dm:41:42';
  const client = { set_update_listener: vi.fn(), getHistory: vi.fn(async () => ({
    topConvSeq: '9007199254740993',
    messages: [{
      ref: { conversation, authorUserId: '42', randomId: '-9007199254740995' },
      convSeq: '9007199254740993',
      sender: { userId: '42' }, timestampMs: 1_000, out: false,
      edited: true, content: { text: { text: '已确认的新版正文' } },
    }],
  })) };
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0],
    client as unknown as Parameters<typeof createPrivateMessagingPort>[1], () => false);
  expect((await port.getHistory(conversation, { limit: 50 })).messages[0])
    .toMatchObject({ edited: true, text: '已确认的新版正文', sequence: '9007199254740993',
      randomId: '-9007199254740995', timestampMs: 1_000 });
});

it('should retain a confirmed manual mark through a numeric receipt only on the frozen connection', async () => {
  type Client = Parameters<typeof createPrivateMessagingPort>[1];
  const makeClient = (marked: boolean) => ({
    set_update_listener: vi.fn(),
    getConfirmedImScope: vi.fn(async () => ({ appId: '901', userId: '41', deviceRef: 'device' })),
    get_local_dialogs_page: vi.fn(async () => ({ dialogs: [{
      app_id: '901', peer_type_name: 'user', peer_id: 42n, top_message: 7n,
      read_inbox_max: marked ? 0n : 7n, read_outbox_max: 0n, unread_count: marked ? 1 : 0, is_unread_mark: marked,
    }], next_offset: null })),
    markRead: vi.fn(async () => { marked = false; }),
  });
  const sdk = {} as Parameters<typeof createPrivateMessagingPort>[0];
  const frozen = createPrivateMessagingPort(sdk, makeClient(true) as unknown as Client, () => false);
  expect((await frozen.port.getDialogs(0, 50)).dialogs[0]).toMatchObject({ unreadMark: true, unread: 1 });
  await frozen.port.markRead('dm:41:42', '7');
  expect((await frozen.port.getDialogs(0, 50)).dialogs[0]).toMatchObject({ unreadMark: true, unread: 0, readInbox: '7' });
  frozen.replaceClient(makeClient(false) as unknown as Client);
  expect((await frozen.port.getDialogs(0, 50)).dialogs[0]).not.toHaveProperty('unreadMark');

  const current = { ...makeClient(true), setWire2DialogUnread: vi.fn(async () => {}) };
  const { port } = createPrivateMessagingPort(sdk, current as unknown as Client, () => false);
  await port.getDialogs(0, 50);
  await port.markRead('dm:41:42', '7');
  expect((await port.getDialogs(0, 50)).dialogs[0]).not.toHaveProperty('unreadMark');
});

it('should project canonical media names, types and sizes while ignoring message-supplied URLs', async () => {
  const conversation = 'dm:41:42';
  const fileId = '7f68b841-9d19-4773-8dd3-d2117967f4e9';
  const history = [
    { type: 'MEDIA_TYPE_PHOTO', mime: 'image/png', name: '照片.png', kind: 'photo' },
    { type: 'MEDIA_TYPE_VIDEO', mime: 'video/mp4', name: '短片.mp4', kind: 'video' },
    { type: 'MEDIA_TYPE_AUDIO', mime: 'audio/wav', name: '声音.wav', kind: 'audio' },
    { type: 'MEDIA_TYPE_FILE', mime: 'text/html', name: '<img onerror=alert(1)>.html', kind: 'file' },
    { type: 'MEDIA_TYPE_PHOTO', mime: 'text/html', name: '伪装.html', kind: 'file' },
  ];
  const messages = history.map((item, index) => ({
    ref: { conversation, authorUserId: '42', randomId: String(index + 1) },
    sender: { userId: '42' }, convSeq: String(index + 1), timestampMs: 1000, out: false,
    content: { media: { type: item.type, caption: index === 0 ? '实拍' : '',
      file: { fileId, mimeType: item.mime, size: '9007199254740993', url: 'https://untrusted.invalid/play' },
      attributes: { fileName: item.name } } },
  }));
  const client = { set_update_listener: vi.fn(), getHistory: vi.fn(async () => ({ messages, topConvSeq: '5' })) };
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0],
    client as unknown as Parameters<typeof createPrivateMessagingPort>[1], () => false);
  const view = await port.getHistory(conversation, { limit: 50 });
  expect(view.messages.map((message) => message.attachment)).toEqual(history.map((item) => ({
    fileId, mimeType: item.mime, sizeBytes: '9007199254740993', fileName: item.name, kind: item.kind,
  })));
  expect(view.messages.map((message) => message.text)).toEqual(['实拍', '', '', '', '']);
  expect(JSON.stringify(view)).not.toContain('untrusted.invalid');
});

it('should fall back per message for malformed and unrelated media without dropping the history page', async () => {
  const conversation = 'dm:41:42';
  const file = { fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', mimeType: 'image/png', size: '67' };
  const photo = { type: 'MEDIA_TYPE_PHOTO', attributes: { fileName: '照片.png' }, file };
  const messages = [
    { ...photo, file: { ...file, fileId: 'javascript:alert(1)' } },
    { ...photo, file: { ...file, size: 67 } },
    { ...photo, file: { ...file, mimeType: 'bad; header' } },
    { ...photo, type: 'MEDIA_TYPE_LOCATION' },
    { ...photo, attributes: { fileName: '伪装\u202Egnp.html' } },
  ].map((media, index) => ({
    ref: { conversation, authorUserId: '42', randomId: String(index + 1) },
    sender: { userId: '42' }, convSeq: String(index + 1), timestampMs: 1000, out: false, content: { media },
  }));
  const client = { set_update_listener: vi.fn(), getHistory: vi.fn(async () => ({ messages, topConvSeq: '5' })) };
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0],
    client as unknown as Parameters<typeof createPrivateMessagingPort>[1], () => false);
  const view = await port.getHistory(conversation, { limit: 50 });
  expect(view.messages).toHaveLength(5);
  expect(view.messages.slice(0, 4).map((message) => message.attachment)).toEqual([undefined, undefined, undefined, undefined]);
  expect(view.messages[4].attachment?.fileName).toBe('附件');
});

it('should expose sending replies only for an SDK with the durable reply export', async () => {
  type Client = Parameters<typeof createPrivateMessagingPort>[1];
  const sdk = {} as Parameters<typeof createPrivateMessagingPort>[0];
  const legacy = { set_update_listener: vi.fn() };
  const queueWire2TextReply = vi.fn(async () => {});
  const withReply = { ...legacy, queueWire2TextReply };
  expect(createPrivateMessagingPort(sdk, legacy as unknown as Client, () => false).port.queueTextReply).toBeUndefined();
  const { port } = createPrivateMessagingPort(sdk, withReply as unknown as Client, () => false);
  await port.queueTextReply!('dm:41:42', 'fixture-id', '9223372036854775807', '确认回复');
  await expect(port.queueTextReply!('dm:41:42', 'fixture-id', '9223372036854775808', '太大的位置')).rejects.toThrow('invalid SDK decimal position');
  expect(queueWire2TextReply).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'fixture-id', '9223372036854775807', '确认回复');
});

it('should retain exact confirmed pin ordering when the frozen client has only the legacy mutation', async () => {
  type Client = Parameters<typeof createPrivateMessagingPort>[1];
  const sdk = {} as Parameters<typeof createPrivateMessagingPort>[0];
  const pinnedPeer = '9007199254740993';
  const snapshot = {
    set_update_listener: vi.fn(),
    toggle_dialog_pin: vi.fn(),
    getConfirmedImScope: vi.fn(async () => ({ appId: '901', userId: '41', deviceRef: 'dev' })),
    get_local_dialogs_page: vi.fn(async () => ({
      dialogs: [
        { app_id: '901', peer_type_name: 'user', peer_id: BigInt(pinnedPeer), top_message: 1n,
          read_inbox_max: 0n, read_outbox_max: 0n, unread_count: 0, pinned_order: 7, is_pinned: true },
        { app_id: '901', peer_type_name: 'user', peer_id: 42n, top_message: 2n,
          read_inbox_max: 0n, read_outbox_max: 0n, unread_count: 0, pinned_order: 9, is_pinned: false },
      ],
      next_offset: null,
    })),
  };
  const { port } = createPrivateMessagingPort(sdk, snapshot as unknown as Client, () => false);
  expect(port.setDialogPinned).toBeUndefined();
  const page = await port.getDialogs(0, 50);
  expect(page.dialogs[0]).toMatchObject({ peerId: pinnedPeer, pinRank: 7 });
  expect(page.dialogs[1]).not.toHaveProperty('pinRank');
  expect(snapshot.toggle_dialog_pin).not.toHaveBeenCalled();
});

it('should read a confirmed group pin and pass the full-width conversation key to the bound client', async () => {
  type Client = Parameters<typeof createPrivateMessagingPort>[1];
  const groupId = '9007199254741099';
  const client = {
    set_update_listener: vi.fn(), getCurrentBasicGroup: vi.fn(),
    setWire2DialogPinned: vi.fn(async () => {}),
    getConfirmedImScope: vi.fn(async () => ({ appId: '901', userId: '41', deviceRef: 'dev' })),
    get_local_dialogs_page: vi.fn(async () => ({ dialogs: [{ app_id: '901', peer_type_name: 'chat',
      peer_id: BigInt(groupId), top_message: 0n, read_inbox_max: 0n, read_outbox_max: 0n,
      unread_count: 0, pinned_order: 9, is_pinned: true }], next_offset: null })),
  };
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0],
    client as unknown as Client, () => false);
  const page = await port.getDialogs(0, 50);
  expect(page.dialogs).toMatchObject([{ groupId, pinRank: 9 }]);
  await port.setDialogPinned!(`chat:${groupId}`, false);
  expect(client.setWire2DialogPinned).toHaveBeenCalledExactlyOnceWith(`chat:${groupId}`, false);
});

it('should retain subscriptions on a verified replacement and ignore events from the retired link', async () => {
  type Client = Parameters<typeof createPrivateMessagingPort>[1];
  type Update = (event: { kind: string }) => void;
  let oldUpdate!: Update;
  let newUpdate!: Update;
  const previous = { set_update_listener: vi.fn((callback: Update) => { oldUpdate = callback; }),
    queueWire2Text: vi.fn(async () => {}) };
  const replacement = { set_update_listener: vi.fn((callback: Update) => { newUpdate = callback; }),
    queueWire2Text: vi.fn(async () => {}) };
  const channel = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], previous as unknown as Client, () => false);
  const listener = vi.fn();
  const stop = channel.port.subscribeChanges(listener);
  oldUpdate({ kind: 'new_message' });
  channel.replaceClient(replacement as unknown as Client);
  oldUpdate({ kind: 'new_message' });
  newUpdate({ kind: 'sync_completed' });
  await channel.port.queueText('dm:41:42', 'fixture-id', '续发');

  expect(listener).toHaveBeenCalledTimes(2);
  expect(previous.queueWire2Text).not.toHaveBeenCalled();
  expect(replacement.queueWire2Text).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'fixture-id', '续发');
  stop();
  newUpdate({ kind: 'new_message' });
  expect(listener).toHaveBeenCalledTimes(2);
});

it('should route only structured direct typing on the current link and preserve exact peer IDs', async () => {
  type Client = Parameters<typeof createPrivateMessagingPort>[1];
  const sdk = {} as Parameters<typeof createPrivateMessagingPort>[0];
  /** Makes an update producer with only the current SDK listener and typing export. */
  function fixture() {
    let update!: (event: object) => void;
    const send = vi.fn(async () => {});
    return {
      client: { set_update_listener: (next: typeof update) => { update = next; }, setWire2Typing: send } as unknown as Client,
      emit: (event: object) => update(event), send,
    };
  }
  const old = fixture();
  const next = fixture();
  let closed = false;
  const channel = createPrivateMessagingPort(sdk, old.client, () => closed);
  const typing = vi.fn();
  const changes = vi.fn();
  channel.port.subscribeTyping?.(typing);
  channel.port.subscribeChanges(changes);
  const userId = '9007199254740993';
  const event = { kind: 'user_typing', peer_type: 'user', peer_id: userId, actor_user_id: userId, is_typing: true };
  old.emit({ ...event, actor_user_id: '42' });
  old.emit({ ...event, peer_type: 'chat' });
  old.emit({ ...event, is_typing: undefined });
  old.emit({ ...event, actor_user_id: 9007199254740992, peer_id: 9007199254740992 });
  old.emit(event);
  channel.replaceClient(next.client);
  old.emit(event);
  next.emit({ ...event, is_typing: false });
  await channel.port.setTyping?.(`dm:41:${userId}`, true);
  expect(typing.mock.calls).toEqual([[{ userId, active: true }], [{ userId, active: false }]]);
  expect(changes).not.toHaveBeenCalled();
  expect(old.send).not.toHaveBeenCalled();
  expect(next.send).toHaveBeenCalledExactlyOnceWith(`dm:41:${userId}`, true);
  closed = true;
  next.emit(event);
  expect(typing).toHaveBeenCalledTimes(2);
});

it('should read typing from the SDK live update envelope without narrowing the actor', () => {
  let update!: (event: object) => void;
  const client = { set_update_listener: (fn: typeof update) => { update = fn; } };
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0],
    client as unknown as Parameters<typeof createPrivateMessagingPort>[1], () => false);
  const listener = vi.fn();
  port.subscribeTyping?.(listener);
  const envelope = { kind: 'user_typing', peer_type: 1, peer_id: 9007199254740992, user_id: 9007199254740992,
    actor_user_id: '9007199254740993', peer_id_string: '9007199254740993', is_typing: false };
  update({ kind: 'user_typing', payloadJson: '{' });
  update({ kind: 'user_typing', payloadJson: JSON.stringify({ ...envelope, kind: 'new_message' }) });
  update({ kind: 'user_typing', payloadJson: JSON.stringify({ ...envelope, peer_type: 2 }) });
  update({ kind: 'user_typing', payloadJson: JSON.stringify(envelope) });
  expect(listener).toHaveBeenCalledExactlyOnceWith({ userId: '9007199254740993', active: false });
});

it('should retain both exact coordinates of a basic-group typing event', () => {
  let update!: (event: object) => void;
  const client = { getCurrentBasicGroup: vi.fn(), set_update_listener: (fn: typeof update) => { update = fn; } };
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0],
    client as unknown as Parameters<typeof createPrivateMessagingPort>[1], () => false);
  const listener = vi.fn();
  port.subscribeTyping?.(listener);
  const groupId = '9007199254741105';
  const userId = '9007199254740993';
  const payload = { kind: 'user_typing', peer_type: 2, peer_id_string: groupId, actor_user_id: userId, is_typing: true };
  update({ kind: payload.kind, payloadJson: JSON.stringify({ ...payload, peer_id_string: undefined, peer_id: Number(groupId) }) });
  update({ ...payload, peer_type: 'channel', peer_id: groupId });
  update({ kind: payload.kind, payloadJson: JSON.stringify(payload) });
  update({ ...payload, peer_type: 'chat', peer_id: groupId, is_typing: false });
  expect(listener.mock.calls).toEqual([[{ groupId, userId, active: true }], [{ groupId, userId, active: false }]]);
});

it('should admit exact group rows from the confirmed SDK and emit scoped membership invalidations', async () => {
  const groupId = '9007199254740993';
  let update!: (value: object) => void;
  const currentGroup = vi.fn(async () => ({ appId: '901', callerId: '41', groupId, title: '研发群' }));
  const client = {
    set_update_listener: vi.fn((fn) => { update = fn; }),
    getConfirmedImScope: vi.fn(async () => ({ appId: '901', userId: '41', deviceRef: 'dev_a' })),
    get_local_dialogs_page: vi.fn(async () => ({ dialogs: [
      { app_id: '901', peer_type_name: 'chat', peer_id: BigInt(groupId), top_message: 7n,
        read_inbox_max: 0n, read_outbox_max: 0n, unread_count: 2 },
    ], next_offset: null })),
    getCurrentBasicGroup: currentGroup,
  } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => false);
  const listener = vi.fn();
  port.subscribeChanges(listener);

  await expect(port.getDialogs(0, 50)).resolves.toEqual({
    dialogs: [{ groupId, topSequence: '7', readInbox: '0', readOutbox: '0', unread: 2 }], nextOffset: null,
  });
  await expect((port as { verifyGroup(id: string): Promise<unknown> }).verifyGroup(groupId))
    .resolves.toEqual({ groupId, title: '研发群' });
  expect(currentGroup).toHaveBeenCalledExactlyOnceWith(groupId);
  update({ kind: 'history_invalidated', peer_type: 2, group_id: groupId, reason: 'group_membership_removed' });
  expect(listener).toHaveBeenCalledExactlyOnceWith({ groupId });
});

it('should preserve signed group message keys and reject an envelope from a different conversation', async () => {
  const conversation = 'chat:9007199254740993';
  const message = {
    ref: { conversation, authorUserId: '42', randomId: '-9223372036854775808' },
    sender: { userId: '42' }, convSeq: '9007199254740997', timestampMs: 1000,
    content: { text: { text: '群消息' } }, out: false,
  };
  const getHistory = vi.fn().mockResolvedValueOnce({ messages: [message], topConvSeq: message.convSeq })
    .mockResolvedValueOnce({ messages: [{ ...message, ref: { ...message.ref, randomId: '5', conversation: 'chat:43' } }], topConvSeq: message.convSeq });
  const client = { set_update_listener: vi.fn(), getHistory } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => false);

  const page = await port.getHistory(conversation, { limit: 50 });
  expect(page.messages[0]).toMatchObject({ randomId: message.ref.randomId, sequence: message.convSeq });
  await expect(port.getHistory(conversation, { limit: 50 })).rejects.toThrow('SDK history conversation mismatch');
});

it('should_preserve_the_sdk_offset_even_when_a_raw_page_contains_only_non_private_dialogs', async () => {
  // given: the SDK describes the next raw offset independently of the visible rows.
  const getPage = vi.fn(async () => ({ dialogs: [{ peer_type_name: 'chat' }], next_offset: 73 }));
  const client = { set_update_listener: vi.fn(), getConfirmedImScope: vi.fn(async () => ({ appId: '901' })),
    get_local_dialogs_page: getPage } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => false);

  // when / then
  await expect(port.getDialogs(0, 50)).resolves.toEqual({ dialogs: [], nextOffset: 73 });
  expect(getPage).toHaveBeenCalledExactlyOnceWith(0, 50, 0);
  await expect(port.getDialogs(73, 50)).rejects.toThrow('invalid SDK dialog offset');
});

it('should_discard_history_that_completes_after_the_account_runtime_is_closed', async () => {
  // given: the transport response is controlled without timers.
  let finish!: (page: { messages: []; topConvSeq: string }) => void;
  let closed = false;
  const client = { set_update_listener: vi.fn(), getHistory: vi.fn(() => new Promise((resolve) => { finish = resolve; })) } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => closed);
  const pending = port.getHistory('dm:41:42', { limit: 50 });
  // when
  closed = true;
  finish({ messages: [], topConvSeq: '0' });
  // then
  await expect(pending).rejects.toThrow('IM runtime is closed');
});

it.each([
  { name: 'foreign conversation', replyTo: { conversation: 'dm:41:43', authorUserId: '42', randomId: '7' } },
  { name: 'numeric author', replyTo: { conversation: 'dm:41:42', authorUserId: 9007199254740992, randomId: '7' } },
  { name: 'zero message ID', replyTo: { conversation: 'dm:41:42', authorUserId: '42', randomId: '0' } },
  { name: 'orphan quote', replyQuote: { text: '片段', offset: 0 } },
  { name: 'negative offset', replyTo: { conversation: 'dm:41:42', authorUserId: '42', randomId: '7' }, replyQuote: { text: '片段', offset: -1 } },
  { name: 'fractional offset', replyTo: { conversation: 'dm:41:42', authorUserId: '42', randomId: '7' }, replyQuote: { text: '片段', offset: 0.5 } },
  { name: 'unsafe offset', replyTo: { conversation: 'dm:41:42', authorUserId: '42', randomId: '7' }, replyQuote: { text: '片段', offset: Number.MAX_SAFE_INTEGER + 1 } },
  { name: 'non-text quote', replyTo: { conversation: 'dm:41:42', authorUserId: '42', randomId: '7' }, replyQuote: { text: { html: '片段' }, offset: 0 } },
])('should_reject_an_invalid_external_reply_projection: $name', async (relation) => {
  // given: malformed data is injected only at the SDK boundary.
  const client = { set_update_listener: vi.fn(), getHistory: vi.fn(async () => ({
    messages: [{ sender: { userId: '42' }, ref: { randomId: '8' }, convSeq: '1',
      content: { text: { text: '回复正文' } }, out: false, timestampMs: 1000, ...relation }], topConvSeq: '1',
  })) } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => false);
  // when / then
  await expect(port.getHistory('dm:41:42', { limit: 50 })).rejects.toThrow();
});

it('should_preserve_authenticated_reply_references_and_quotes_without_narrowing_identifiers', async () => {
  // given: a canonical history response from the external SDK boundary.
  const getHistory = vi.fn(async () => ({ messages: [{
    ref: { conversation: 'dm:41:42', authorUserId: '42', randomId: '9007199254740995' },
    sender: { userId: '42' }, convSeq: '9007199254740996', out: false, timestampMs: 1000,
    content: { text: { text: '回复正文' } },
    replyTo: { conversation: 'dm:41:42', authorUserId: '9007199254740993', randomId: '9007199254740994' },
    replyQuote: { text: '<img src=x onerror=alert(1)> 引用', offset: 0 },
  }], topConvSeq: '9007199254740996' }));
  const client = { set_update_listener: vi.fn(), getHistory } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => false);
  // when
  const page = await port.getHistory('dm:41:42', { limit: 50 });
  // then
  expect(page.messages).toEqual([{
    authorId: '42', randomId: '9007199254740995', sequence: '9007199254740996',
    text: '回复正文', outgoing: false, timestampMs: 1000,
    reply: { authorId: '9007199254740993', randomId: '9007199254740994',
      quote: { text: '<img src=x onerror=alert(1)> 引用', offset: 0 } },
  }]);
  expect(getHistory).toHaveBeenCalledExactlyOnceWith('dm:41:42', { limit: 50 });
});

it('should_use_scoped_sdk_user_discovery_without_narrowing_public_user_identifiers', async () => {
  // given: only the external WASM boundary is replaced.
  const user = { userId: '9007199254740993', username: 'bob0000000000042', displayName: 'Bob' };
  const search = vi.fn(async () => [user]);
  const client = { set_update_listener: vi.fn(), searchImUsers: search } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => false);
  // when
  const users = await port.searchUsers('Bob');
  // then
  expect(users).toEqual([user]);
  expect(search).toHaveBeenCalledExactlyOnceWith('Bob',20);
});

it('should_read_display_names_and_usernames_from_the_scoped_public_profile_api', async () => {
  // given
  const user = { userId: '42', username: 'bob0000000000042', displayName: 'Bob' };
  const read = vi.fn(async () => user);
  const client = { set_update_listener: vi.fn(), getImUserProfile: read,
    users_get_full_user: vi.fn(async () => ({ user_id: 42n })) } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  class PeerId { constructor(_kind: unknown, _id: bigint, _access: bigint) {} }
  const sdk = { PeerId, PeerType: { User: 0 } } as unknown as Parameters<typeof createPrivateMessagingPort>[0];
  const { port } = createPrivateMessagingPort(sdk, client, () => false);
  // when
  const profile = await port.verifyPeer('42');
  // then
  expect(profile).toEqual(user);
  expect(read).toHaveBeenCalledExactlyOnceWith('42');
});

it('should_keep_verified_presence_only_on_the_exact_public_profile', async () => {
  const user = { userId: '42', username: 'bob0000000000042', displayName: 'Bob' };
  const online = { state: 'online', expiresAt: Date.now() + 30_000 };
  const read = vi.fn()
    .mockResolvedValueOnce({ ...user, presence: online })
    .mockResolvedValueOnce({ ...user, presence: { state: 'offline' } })
    .mockResolvedValueOnce({ ...user, presence: { state: 'online', expiresAt: 'tomorrow' } })
    .mockResolvedValueOnce(user);
  const client = { set_update_listener: vi.fn(), getImUserProfile: read,
    searchImUsers: vi.fn(async () => [{ ...user, presence: online }]) } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => false);

  await expect(port.verifyPeer('42')).resolves.toEqual({ ...user, presence: online });
  await expect(port.verifyPeer('42')).resolves.toEqual({ ...user, presence: { state: 'offline' } });
  await expect(port.verifyPeer('42')).resolves.toEqual(user);
  await expect(port.verifyPeer('42')).resolves.toEqual(user);
  await expect(port.searchUsers('Bob')).resolves.toEqual([user]);
});

it.each([
  { userId: '9007199254740992.5', username: 'bob0000000000042', displayName: 'Bob' },
  { userId: '42', username: null, displayName: 'Bob' },
  { userId: '42', username: 'not-a-public-name', displayName: 'Bob' },
  { userId: '42', username: 'bob0000000000042', displayName: '' },
])('should_reject_a_malformed_external_public_user_projection: $userId/$username/$displayName', async (user) => {
  const client = { set_update_listener: vi.fn(), searchImUsers: vi.fn(async () => [user]) } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => false);
  await expect(port.searchUsers('Bob')).rejects.toThrow();
});

it('should_discard_a_user_search_that_completes_after_the_account_runtime_is_closed', async () => {
  let finish!: (value: { userId: string; username: string; displayName: string }[]) => void;
  let closed = false;
  const client = { set_update_listener: vi.fn(), searchImUsers: vi.fn(() => new Promise((resolve) => { finish = resolve; })) } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => closed);
  const pending = port.searchUsers('Bob');
  closed = true;
  finish([{ userId: '42', username: 'bob0000000000042', displayName: 'Bob' }]);
  await expect(pending).rejects.toThrow('IM runtime is closed');
});

it('should_reject_a_public_profile_with_a_different_confirmed_identity', async () => {
  const client = { set_update_listener: vi.fn(), getImUserProfile: vi.fn(async () => ({ userId: '43', username: 'bob0000000000042', displayName: 'Bob' })) } as unknown as Parameters<typeof createPrivateMessagingPort>[1];
  const { port } = createPrivateMessagingPort({} as Parameters<typeof createPrivateMessagingPort>[0], client, () => false);
  await expect(port.verifyPeer('42')).rejects.toThrow('peer identity mismatch');
});
