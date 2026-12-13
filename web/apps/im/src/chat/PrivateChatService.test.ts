import { expect, it, onTestFinished, vi } from 'vitest';
import { createHash, webcrypto } from 'node:crypto';
import { PrivateChatService } from './PrivateChatService';
import type { DeliveryState, IncomingMessageNotice, PrivateMessage, PrivateMessagingPort } from './contracts';

/** Supplies an explicit external SDK boundary; unused operations fail rather than fabricate results. */
function port(): PrivateMessagingPort {
  return {
    searchUsers: vi.fn(async () => { throw new Error('unexpected search'); }),
    verifyPeer: vi.fn(async () => { throw new Error('unexpected peer query'); }),
    getDialogs: vi.fn(async () => { throw new Error('unexpected dialog query'); }),
    getHistory: vi.fn(async () => { throw new Error('unexpected history query'); }),
    createClientMessageId: vi.fn(() => { throw new Error('unexpected message creation'); }),
    queueText: vi.fn(async () => { throw new Error('unexpected send'); }),
    getDeliveryState: vi.fn(async () => { throw new Error('unexpected delivery query'); }),
    markRead: vi.fn(async () => { throw new Error('unexpected read'); }),
    subscribeChanges: vi.fn(() => { throw new Error('unexpected subscription'); }),
  };
}

/** Controls completion order at the external history boundary without sleeps. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

it('should coalesce repeated read events for a position until its server receipt arrives', async () => {
  const sdk = port();
  const position = '9007199254740993';
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getHistory).mockResolvedValue({ topSequence: position, messages: [{
    authorId: '42', randomId: '1', sequence: position, timestampMs: 1000, text: '已显示', outgoing: false,
  }] });
  const receipt = deferred<void>();
  vi.mocked(sdk.markRead).mockImplementation(() => receipt.promise);
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.openUser('42');
  const rendered = service.getSnapshot();
  const first = service.markSelectedRead(rendered);
  const duplicate = service.markSelectedRead(rendered);
  expect(sdk.markRead).toHaveBeenCalledExactlyOnceWith('dm:41:42', position);
  receipt.resolve();
  await Promise.all([first, duplicate]);
  await service.markSelectedRead(rendered);
  expect(sdk.markRead).toHaveBeenCalledTimes(1);
});

it('should retain the unread count when an older read receipt arrives after a new message', async () => {
  const sdk = port();
  const first: PrivateMessage = { authorId: '42', randomId: '1', sequence: '9007199254740993', timestampMs: 1000, text: '先到的消息', outgoing: false };
  const latest = { ...first, randomId: '2', sequence: '9007199254740994', text: '稍后到达' };
  let messages = [first];
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getDialogs).mockImplementation(async () => ({
    dialogs: [{ peerId: '42', topSequence: messages.at(-1)!.sequence, readInbox: '0', readOutbox: '0', unread: messages.length }], nextOffset: null,
  }));
  vi.mocked(sdk.getHistory).mockImplementation(async () => ({ messages, topSequence: messages.at(-1)!.sequence }));
  const receipt = deferred<void>();
  vi.mocked(sdk.markRead).mockImplementationOnce(() => receipt.promise).mockResolvedValueOnce(undefined);
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.loadConversations();
  await service.openUser('42');
  const oldRead = service.markSelectedRead(service.getSnapshot());
  messages = [first, latest];
  await service.refresh();
  receipt.resolve();
  await oldRead;
  expect(service.getSnapshot().conversations[0].unread).toBe(2);

  await service.markSelectedRead(service.getSnapshot());
  expect(sdk.markRead).toHaveBeenLastCalledWith('dm:41:42', latest.sequence);
  expect(service.getSnapshot().conversations[0].unread).toBe(0);
});

it('should wait for the rendered history before acknowledging a newly published inbound position', async () => {
  const sdk = port();
  const first: PrivateMessage = { authorId: '42', randomId: '1', sequence: '9007199254740993', timestampMs: 1000, text: '当前显示', outgoing: false };
  const latest = { ...first, randomId: '2', sequence: '9007199254740994', text: '等待页面提交' };
  let messages = [first];
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getDialogs).mockImplementation(async () => ({
    dialogs: [{ peerId: '42', topSequence: messages.at(-1)!.sequence, readInbox: '0', readOutbox: '0', unread: messages.length }], nextOffset: null,
  }));
  vi.mocked(sdk.getHistory).mockImplementation(async () => ({ messages, topSequence: messages.at(-1)!.sequence }));
  vi.mocked(sdk.markRead).mockResolvedValue(undefined);
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.loadConversations();
  await service.openUser('42');
  const rendered = service.getSnapshot();
  messages = [first, latest];
  await service.refresh();

  await service.markSelectedRead(rendered);
  expect(sdk.markRead).not.toHaveBeenCalled();
  expect(service.getSnapshot().conversations[0].unread).toBe(2);

  await service.markSelectedRead(service.getSnapshot());
  expect(sdk.markRead).toHaveBeenCalledExactlyOnceWith('dm:41:42', latest.sequence);
  expect(service.getSnapshot().conversations[0].unread).toBe(0);
});

it('should keep applying private arrivals while a directory profile is waiting', async () => {
  const sdk = port();
  const message = (sequence: string): PrivateMessage => ({
    authorId: '42', randomId: sequence, sequence, text: sequence, outgoing: false, timestampMs: 1000,
  });
  const first = message('9007199254740993');
  const second = message('9007199254740994');
  const third = message('9007199254740995');
  const entered = deferred<void>();
  const directory = deferred<{ userId: string; displayName: string }>();
  const profile = { userId: '43', displayName: 'Carol' };
  let messages = [first];
  vi.mocked(sdk.verifyPeer).mockImplementation(async (userId) => {
    if (userId === '42') return { userId, displayName: 'Bob' };
    entered.resolve();
    return directory.promise;
  });
  const staleRow = { peerId: '42', topSequence: second.sequence, readInbox: first.sequence, readOutbox: '0', unread: 1 };
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [staleRow, { ...staleRow, peerId: '43' }], nextOffset: null });
  vi.mocked(sdk.getHistory).mockImplementation(async () => ({ messages, topSequence: messages.at(-1)!.sequence }));
  vi.mocked(sdk.markRead).mockResolvedValue(undefined);
  let reference = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => `conv_${++reference}`);
  await service.openUser('42');
  messages = [first, second];
  const refreshing = service.refresh();
  try {
    await entered.promise;
    await vi.waitFor(() => expect(service.getSnapshot().messages).toEqual([first, second]));
    messages = [first, second, third];
    const refreshingAgain = service.refresh();
    await vi.waitFor(() => expect(service.getSnapshot().messages).toEqual([first, second, third]));
    expect(sdk.getDialogs).toHaveBeenCalledTimes(1);
    await service.markSelectedRead(service.getSnapshot());
    expect(sdk.markRead).toHaveBeenCalledExactlyOnceWith('dm:41:42', third.sequence);

    directory.resolve(profile);
    await Promise.all([refreshing, refreshingAgain]);
    expect(sdk.getDialogs).toHaveBeenCalledTimes(2);
    expect(service.getSnapshot().conversations.find((item) => item.label === 'Bob')?.unread).toBe(0);
    expect(service.getSnapshot().conversations.some((item) => item.label === 'Carol')).toBe(true);
  } finally {
    directory.resolve(profile);
    await refreshing;
    service.dispose();
  }
});

it('should discard an in-flight group history when the parallel list read revokes access', async () => {
  const groupId = '9007199254741190';
  const started = deferred<void>();
  const history = deferred<Awaited<ReturnType<PrivateMessagingPort['getHistory']>>>();
  const verifyGroup = vi.fn()
    .mockResolvedValueOnce({ groupId, title: '讨论群' })
    .mockImplementationOnce(async () => { await started.promise; throw { kind: 'GroupUnavailable' }; });
  const sdk = { ...port(), verifyGroup };
  vi.mocked(sdk.getDialogs).mockResolvedValue({
    dialogs: [{ groupId, topSequence: '9', readInbox: '0', readOutbox: '0', unread: 1 }], nextOffset: null,
  });
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({ messages: [], topSequence: '0' }).mockImplementationOnce(() => {
    started.resolve();
    return history.promise;
  });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'group-reference');
  await service.openCreatedGroup(groupId);
  const refreshing = service.refresh();
  try {
    await vi.waitFor(() => expect(service.getSnapshot().selectedId).toBeNull());
    history.resolve({ messages: [{ authorId: '42', randomId: '9', sequence: '9', text: '延迟的群消息',
      outgoing: false, timestampMs: 1000 }], topSequence: '9' });
    await refreshing;
    expect(service.getSnapshot()).toEqual({ conversations: [], messages: [], selectedId: null });
  } finally {
    history.resolve({ messages: [], topSequence: '0' });
    service.dispose();
  }
});

it('should open a searched contact after the previously displayed group is revoked', async () => {
  const groupId = '9007199254741190';
  const peer = { userId: '42', displayName: '同名同事', username: 'bob0000000000042' };
  const profile = deferred<typeof peer>();
  const sdk = { ...port(), verifyGroup: vi.fn(async (id: string) => ({ groupId: id, title: '旧群聊' })) };
  vi.mocked(sdk.verifyPeer).mockReturnValue(profile.promise);
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({
    topSequence: '9', messages: [{ authorId: '43', randomId: '9', sequence: '9', text: '旧群历史', outgoing: false, timestampMs: 1000 }],
  }).mockResolvedValueOnce({
    topSequence: '12', messages: [{ authorId: peer.userId, randomId: '12', sequence: '12', text: '联系人历史', outgoing: false, timestampMs: 1000 }],
  });
  let nextRef = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => `conv_${++nextRef}`);
  await service.openCreatedGroup(groupId);
  const pending = service.openUser(peer.userId);
  expect(sdk.verifyPeer).toHaveBeenCalledExactlyOnceWith(peer.userId);
  service.invalidateGroup(groupId);
  expect(service.getSnapshot()).toEqual({ conversations: [], selectedId: null, messages: [] });

  profile.resolve(peer);
  await expect(pending).resolves.toMatchObject({ id: 'conv_2' });
  expect(sdk.getHistory).toHaveBeenLastCalledWith('dm:41:42', { limit: 50 });
  expect(service.getSnapshot()).toMatchObject({
    selectedId: 'conv_2', conversations: [{ label: peer.displayName, username: peer.username }],
    messages: [{ text: '联系人历史' }],
  });
});

it('should discard an older page and a search position that return after the selected group is revoked', async () => {
  const groupId = '9007199254741190';
  const pendingPage = deferred<{ messages: PrivateMessage[]; topSequence: string }>();
  const pendingSearchPosition = deferred<{ messages: PrivateMessage[]; topSequence: string }>();
  const visible: PrivateMessage = {
    authorId: '43', randomId: '9', sequence: '9', text: '当前群历史', outgoing: false, timestampMs: 1000,
  };
  const sdk = { ...port(), verifyGroup: vi.fn(async (id: string) => ({ groupId: id, title: '旧群聊' })) };
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({ messages: [visible], topSequence: visible.sequence })
    .mockImplementation((_key, query) => query.around ? pendingSearchPosition.promise : pendingPage.promise);
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.openCreatedGroup(groupId);
  const earlier = service.loadOlder();
  const reveal = service.revealSearchResult('selected', '5');
  await vi.waitFor(() => expect(sdk.getHistory).toHaveBeenCalledWith(`chat:${groupId}`, { before: '9', limit: 50 }));

  service.invalidateGroup(groupId);
  const stale = { ...visible, sequence: '5', randomId: '5', text: '晚到的旧群正文' };
  pendingSearchPosition.resolve({ messages: [stale], topSequence: visible.sequence });
  pendingPage.resolve({ messages: [stale], topSequence: visible.sequence });
  await expect(reveal).resolves.toBe('stale');
  await earlier;
  expect(service.getSnapshot()).toEqual({ conversations: [], selectedId: null, messages: [] });
});

it('should finish opening a different group after the displayed group loses membership', async () => {
  const oldGroup = '9007199254741190';
  const targetGroup = '9007199254741191';
  const profile = deferred<{ groupId: string; title: string }>();
  const verifyGroup = vi.fn((groupId: string) => groupId === oldGroup
    ? Promise.resolve({ groupId, title: '旧群聊' }) : profile.promise);
  const sdk = { ...port(), verifyGroup };
  vi.mocked(sdk.getHistory).mockResolvedValue({ topSequence: '0', messages: [] });
  let nextRef = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => `conv_${++nextRef}`);
  await service.openCreatedGroup(oldGroup);

  const opening = service.openCreatedGroup(targetGroup);
  service.invalidateGroup(oldGroup);
  expect(service.getSnapshot()).toEqual({ conversations: [], selectedId: null, messages: [] });
  profile.resolve({ groupId: targetGroup, title: '仍可打开的群' });

  await expect(opening).resolves.toMatchObject({ id: 'conv_2' });
  expect(sdk.getHistory).toHaveBeenLastCalledWith(`chat:${targetGroup}`, { limit: 50 });
  expect(service.getSnapshot()).toMatchObject({
    selectedId: 'conv_2', conversations: [{ label: '仍可打开的群' }],
  });
});

it('should retain an authorized new list row while another group is removed from the same page', async () => {
  const removedGroup = '9007199254741190';
  const allowedGroup = '9007199254741191';
  const profile = deferred<{ groupId: string; title: string }>();
  const verifyGroup = vi.fn((groupId: string) => groupId === removedGroup
    ? Promise.resolve({ groupId, title: '旧群聊' }) : profile.promise);
  const sdk = { ...port(), verifyGroup };
  const row = { topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 };
  vi.mocked(sdk.getDialogs).mockResolvedValue({
    dialogs: [{ ...row, groupId: removedGroup }, { ...row, groupId: allowedGroup }], nextOffset: null,
  });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'allowed');
  const refresh = service.loadConversations();
  await vi.waitFor(() => expect(verifyGroup).toHaveBeenCalledWith(allowedGroup));
  service.invalidateGroup(removedGroup);
  profile.resolve({ groupId: allowedGroup, title: '仍获准的群' });
  await refresh;

  expect(service.getSnapshot()).toEqual({
    conversations: [{ id: 'allowed', label: '仍获准的群', unread: 0, kind: 'group' }],
    selectedId: null, messages: [],
  });
});

it.each([['the target group', '9007199254741191'], ['all groups', null]])(
  'should discard an opening history when membership is revoked for %s',
  async (_description, invalidation) => {
    const groupId = '9007199254741191';
    const history = deferred<{ topSequence: string; messages: PrivateMessage[] }>();
    const sdk = { ...port(), verifyGroup: vi.fn(async (id: string) => ({ groupId: id, title: '正在核验的群' })) };
    vi.mocked(sdk.getHistory).mockReturnValue(history.promise);
    const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'group');
    const opening = service.openCreatedGroup(groupId);
    await vi.waitFor(() => expect(sdk.getHistory).toHaveBeenCalledWith(`chat:${groupId}`, { limit: 50 }));

    service.invalidateGroup(invalidation);
    history.resolve({ topSequence: '2', messages: [{
      authorId: '42', randomId: '2', sequence: '2', text: '迟到的旧群消息', outgoing: false, timestampMs: 1000,
    }] });
    await expect(opening).resolves.toBeNull();
    expect(service.getSnapshot()).toEqual({ conversations: [], selectedId: null, messages: [] });
  },
);

it('should revoke a group and abort its attachment upload when another group was invalidated first', async () => {
  const activeGroup = '9007199254741190';
  const otherGroup = '9007199254741191';
  const started = deferred<void>();
  const denyHistory = deferred<void>();
  const file = { fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', kind: 'file' as const };
  const uploadReceipt = deferred<typeof file>();
  const upload = vi.fn((_key: string, _id: string, _file: File, _signal: AbortSignal) => uploadReceipt.promise);
  const queue = vi.fn(async () => {});
  const sdk = { ...port(), verifyGroup: vi.fn(async (groupId: string) => ({ groupId, title: groupId })),
    attachmentUploads: { upload, queue } };
  const positions = { topSequence: '9', readInbox: '0', readOutbox: '0', unread: 0 };
  vi.mocked(sdk.getDialogs).mockResolvedValue({
    dialogs: [{ groupId: activeGroup, ...positions }, { groupId: otherGroup, ...positions }],
    nextOffset: null,
  });
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({
    messages: [{ authorId: '42', randomId: '9', sequence: '9', text: '旧成员能看到的历史', outgoing: false, timestampMs: 1000 }],
    topSequence: '9',
  }).mockImplementationOnce(async () => {
    started.resolve();
    await denyHistory.promise;
    throw { kind: 'GroupUnavailable' };
  });
  vi.mocked(sdk.createClientMessageId).mockReturnValue('pending-group-file');
  let nextRef = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => `group-${++nextRef}`);
  await service.loadConversations();
  await service.openCreatedGroup(activeGroup);
  service.selectAttachments([new File(['data'], '群附件.txt')]);
  const sending = service.sendAttachment('pending-group-file', '未提交的附言');
  const signal = upload.mock.calls[0][3];
  const refreshing = service.refresh();
  void refreshing.catch(() => {});
  try {
    await started.promise;
    vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [], nextOffset: null });
    service.invalidateGroup(otherGroup);
    expect(signal.aborted).toBe(false);
    denyHistory.resolve();
    await expect(refreshing).rejects.toMatchObject({ kind: 'GroupUnavailable' });
    expect(signal.aborted).toBe(true);
    expect(service.getSnapshot()).toEqual({ conversations: [], selectedId: null, messages: [] });
    uploadReceipt.resolve(file);
    await sending;
    expect(queue).not.toHaveBeenCalled();
  } finally {
    denyHistory.resolve();
    service.dispose();
    uploadReceipt.resolve(file);
    await sending;
  }
});

it('should remove a denied group from the list even if another group was already invalidated', async () => {
  const activeGroup = '9007199254741190';
  const otherGroup = '9007199254741191';
  const started = deferred<void>();
  const denyProfile = deferred<void>();
  const verified = (groupId: string) => ({ groupId, title: groupId });
  const sdk = { ...port(), verifyGroup: vi.fn(async (groupId: string) => verified(groupId)) };
  const positions = { topSequence: '9', readInbox: '0', readOutbox: '0', unread: 0 };
  vi.mocked(sdk.getDialogs).mockResolvedValue({
    dialogs: [{ groupId: activeGroup, ...positions }, { groupId: otherGroup, ...positions }],
    nextOffset: null,
  });
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '9' });
  let nextRef = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => `group-${++nextRef}`);
  await service.loadConversations();
  await service.openCreatedGroup(activeGroup);
  sdk.verifyGroup.mockImplementation(async (groupId) => {
    if (groupId !== activeGroup) return verified(groupId);
    started.resolve();
    await denyProfile.promise;
    throw { kind: 'GroupUnavailable' };
  });
  const refreshing = service.loadConversations();
  try {
    await started.promise;
    service.invalidateGroup(otherGroup);
    denyProfile.resolve();
    await refreshing;
    expect(service.getSnapshot()).toEqual({ conversations: [], selectedId: null, messages: [] });
  } finally {
    denyProfile.resolve();
    service.dispose();
  }
});

it('should keep a rejoined group open when its earlier directory check is denied', async () => {
  const groupId = '9007199254741190';
  const started = deferred<void>();
  const denyProfile = deferred<void>();
  const sdk = { ...port(), verifyGroup: vi.fn(async () => ({ groupId, title: '群聊' })) };
  vi.mocked(sdk.getDialogs).mockResolvedValue({
    dialogs: [{ groupId, topSequence: '9', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null,
  });
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '9' });
  let nextRef = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => `group-${++nextRef}`);
  await service.loadConversations();
  await service.openCreatedGroup(groupId);
  const original = service.getSnapshot().selectedId;
  sdk.verifyGroup.mockImplementationOnce(async () => {
    started.resolve();
    await denyProfile.promise;
    throw { kind: 'GroupUnavailable' };
  });
  const refreshing = service.loadConversations();
  try {
    await started.promise;
    service.invalidateGroup(groupId);
    const rejoined = await service.openCreatedGroup(groupId);
    expect(rejoined?.id).toBeTruthy();
    expect(rejoined?.id).not.toBe(original);
    denyProfile.resolve();
    await refreshing;
    expect(service.getSnapshot().selectedId).toBe(rejoined?.id);
    expect(service.getSnapshot().conversations.map(({ id }) => id)).toEqual([rejoined?.id]);
  } finally {
    denyProfile.resolve();
    service.dispose();
  }
});

it('should scope group announcements to the selected identity and the authoritative dialog position', async () => {
  let receive: ((notice: IncomingMessageNotice) => void) | undefined;
  const unsubscribe = vi.fn();
  const sdk = { ...port(),
    verifyGroup: vi.fn(async (groupId: string) => ({ groupId, title: '工程讨论' })),
    subscribeIncoming: vi.fn((listener: (notice: IncomingMessageNotice) => void) => {
      receive = listener;
      return unsubscribe;
    }),
  };
  const groupId = '9007199254740995';
  const before = '9007199254741050';
  const dialogTop = '9007199254741150';
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ groupId, topSequence: dialogTop,
    readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  vi.mocked(sdk.getHistory).mockResolvedValue({ topSequence: dialogTop, messages: [{
    authorId: '42', randomId: '1', sequence: before, timestampMs: 1000, text: '之前的会议记录', outgoing: false,
  }] });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  const announce = vi.fn();
  expect(service.subscribeCurrentIncoming('selected', announce)).toBeUndefined();
  await service.loadConversations();
  await service.openCreatedGroup(groupId, { around: before });
  expect(service.subscribeCurrentIncoming('selected', announce)).toBe(unsubscribe);
  const notice: IncomingMessageNotice = { kind: 'group', appId: '901', id: groupId, authorId: '42',
    sequence: '9007199254741152', sentAt: 1000 };

  receive?.({ ...notice, sequence: dialogTop });
  receive?.({ ...notice, kind: 'private' });
  receive?.({ ...notice, appId: '902' });
  receive?.(notice);
  receive?.({ ...notice, sequence: '9007199254741151' });
  receive?.(notice);
  expect(announce).toHaveBeenCalledTimes(2);
  service.dispose();
  receive?.({ ...notice, sequence: '9007199254741153' });
  expect(announce).toHaveBeenCalledTimes(2);
});

it('should cancel the original attachment upload when a failed draft is discarded', async () => {
  const upload = vi.fn(async () => { throw new Error('upload interrupted'); });
  const cancel = vi.fn(async () => {});
  const queue = vi.fn(async () => {});
  const sdk = { ...port(), attachmentUploads: { upload, cancel, queue } };
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  vi.mocked(sdk.createClientMessageId).mockReturnValue('attachment-id');
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.openUser('42');
  service.selectAttachments([new File(['data'], 'notes.txt')]);
  await service.sendAttachment('attachment-id', '说明');
  expect(service.getAttachments()[0].stage).toBe('upload-failed');

  service.removeAttachment('attachment-id');

  expect(service.getAttachments()).toEqual([]);
  expect(cancel).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'attachment-id');
  expect(queue).not.toHaveBeenCalled();
});

it('should re-upload the same attachment after a final 404 with a fresh request and the original caption', async () => {
  const expired = { fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', kind: 'file' as const };
  const replacement = { fileId: '7f68b841-9d19-4773-8dd3-d2117967f4ea', kind: 'file' as const };
  const upload = vi.fn().mockResolvedValueOnce(expired).mockResolvedValueOnce(replacement);
  const queue = vi.fn(async () => {});
  const sdk = { ...port(), attachmentUploads: { upload, queue } };
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ peerId: '42', topSequence: '1', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  vi.mocked(sdk.createClientMessageId).mockReturnValueOnce('first-attachment').mockReturnValueOnce('fresh-attachment');
  vi.mocked(sdk.getDeliveryState).mockImplementation(async (id) => id === 'first-attachment'
    ? { state: 'rejected', code: 404 } : { state: 'sent', convSeq: '1', randomId: '2', pts: '3' });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  const file = new File(['original data'], 'notes.txt');
  await service.openUser('42');
  service.selectAttachments([file]);
  await service.sendAttachment('first-attachment', '原附言');
  await service.refreshDelivery();
  expect(service.getAttachments()).toMatchObject([{ id: 'first-attachment', stage: 'rejected' }]);
  expect(upload).toHaveBeenCalledOnce();
  expect(queue).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'first-attachment', expired, '原附言');

  const [retry, duplicate] = await Promise.all([
    service.sendAttachment('first-attachment', '这是一段新草稿'),
    service.sendAttachment('first-attachment', '这是一段新草稿'),
  ]);
  expect(retry).toEqual({ caption: '原附言' });
  expect(duplicate).toBeUndefined();
  expect(upload.mock.calls.map(([conversation, id, bytes]) => [conversation, id, bytes]))
    .toEqual([['dm:41:42', 'first-attachment', file], ['dm:41:42', 'fresh-attachment', file]]);
  expect(queue).toHaveBeenCalledTimes(2);
  expect(queue).toHaveBeenLastCalledWith('dm:41:42', 'fresh-attachment', replacement, '原附言');
  expect(service.getAttachments()).toMatchObject([{ id: 'fresh-attachment', stage: 'queued' }]);

  await service.refreshDelivery();
  expect(service.getAttachments()).toEqual([]);
  expect(sdk.getDeliveryState).toHaveBeenLastCalledWith('fresh-attachment');
});

it('should distinguish a definite attachment queue failure from an earlier uncertain submission', async () => {
  const attachment = { fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', kind: 'file' as const };
  const upload = vi.fn(async () => attachment);
  const queue = vi.fn().mockRejectedValueOnce({ kind: 'NotReady' })
    .mockRejectedValueOnce(new Error('attachment queue response lost'))
    .mockRejectedValueOnce({ kind: 'NotReady' }).mockResolvedValueOnce(undefined);
  const sdk = { ...port(), attachmentUploads: { upload, queue } };
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ peerId: '42', topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  vi.mocked(sdk.createClientMessageId).mockReturnValue('attachment-id');
  vi.mocked(sdk.getDeliveryState).mockResolvedValue(null);
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.openUser('42');
  service.selectAttachments([new File(['data'], 'notes.txt')]);

  await service.sendAttachment('attachment-id', '原附言');
  expect(service.getAttachments()).toMatchObject([{ id: 'attachment-id', stage: 'submit-failed' }]);
  await service.refreshDelivery();
  expect(sdk.getDeliveryState).not.toHaveBeenCalled();

  await service.sendAttachment('attachment-id', '其他草稿');
  expect(service.getAttachments()[0].stage).toBe('submit-uncertain');
  await service.sendAttachment('attachment-id', '其他草稿');
  service.removeAttachment('attachment-id');
  expect(service.getAttachments()).toMatchObject([{ id: 'attachment-id', stage: 'submit-uncertain' }]);
  await service.refreshDelivery();
  expect(sdk.getDeliveryState).toHaveBeenCalledExactlyOnceWith('attachment-id');

  expect(await service.sendAttachment('attachment-id', '其他草稿')).toEqual({ caption: '原附言' });
  expect(upload).toHaveBeenCalledOnce();
  expect(queue.mock.calls).toEqual(Array.from({ length: 4 }, () => ['dm:41:42', 'attachment-id', attachment, '原附言']));
  expect(service.getAttachments()[0].stage).toBe('queued');
});

it('should reconcile an uncertain attachment submission through its original durable receipt', async () => {
  const upload = vi.fn(async () => ({ fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', kind: 'file' as const }));
  const queue = vi.fn(async () => { throw new Error('reply lost after enqueue'); });
  const sdk = { ...port(), attachmentUploads: { upload, queue } };
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ peerId: '42', topSequence: '1', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  vi.mocked(sdk.createClientMessageId).mockReturnValue('attachment-id');
  vi.mocked(sdk.getDeliveryState).mockResolvedValueOnce({ state: 'queued' })
    .mockResolvedValueOnce({ state: 'sent', convSeq: '1', randomId: '2', pts: '3' });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.openUser('42');
  service.selectAttachments([new File(['data'], 'notes.txt')]);
  await service.sendAttachment('attachment-id', '说明');
  service.removeAttachment('attachment-id');
  await service.refreshDelivery();
  expect(sdk.getDeliveryState).toHaveBeenCalledExactlyOnceWith('attachment-id');
  expect(service.getAttachments()).toMatchObject([{ id: 'attachment-id', stage: 'queued' }]);

  await service.refreshDelivery();
  expect(service.getAttachments()).toEqual([]);
  expect(queue).toHaveBeenCalledOnce();
  expect(sdk.getHistory).toHaveBeenCalledTimes(2);
});

it('should settle a text receipt when an attachment receipt read fails temporarily', async () => {
  const upload = vi.fn(async () => ({ fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', kind: 'file' as const }));
  const queue = vi.fn(async () => { throw new Error('attachment submission response lost'); });
  const sdk = { ...port(), attachmentUploads: { upload, queue } };
  const text = { authorId: '41', randomId: '1', sequence: '1', timestampMs: 1000, text: '后续文本', outgoing: true };
  const attachment = { authorId: '41', randomId: '2', sequence: '2', timestampMs: 2000, text: '原附言', outgoing: true };
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ peerId: '42', topSequence: '2', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({ messages: [], topSequence: '0' })
    .mockResolvedValueOnce({ messages: [text], topSequence: '1' })
    .mockResolvedValueOnce({ messages: [text, attachment], topSequence: '2' });
  vi.mocked(sdk.createClientMessageId).mockReturnValueOnce('attachment-id').mockReturnValueOnce('text-id');
  vi.mocked(sdk.queueText).mockResolvedValue(undefined);
  let attachmentRead = 0;
  vi.mocked(sdk.getDeliveryState).mockImplementation(async (id) => {
    if (id === 'text-id') return { state: 'sent', convSeq: '1', randomId: '1', pts: '1' };
    expect(id).toBe('attachment-id');
    if (++attachmentRead === 1) throw new Error('attachment receipt read unavailable');
    return { state: 'sent', convSeq: '2', randomId: '2', pts: '2' };
  });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.openUser('42');
  service.selectAttachments([new File(['data'], 'notes.txt')]);
  await service.sendAttachment('attachment-id', '原附言');
  await service.sendText(text.text);

  await expect(service.refreshDelivery()).resolves.toBeUndefined();
  expect(service.getSnapshot().messages).toEqual([text]);
  expect(service.getAttachments()).toMatchObject([{ id: 'attachment-id', stage: 'submit-uncertain' }]);
  expect(service.hasPendingMessages()).toBe(false);

  await service.refreshDelivery();
  expect(service.getSnapshot().messages).toEqual([text, attachment]);
  expect(service.getAttachments()).toEqual([]);
  expect(upload).toHaveBeenCalledOnce();
  expect(queue).toHaveBeenCalledOnce();
  expect(sdk.queueText).toHaveBeenCalledOnce();
});

it('should settle other receipts while polling a slow attachment only once', async () => {
  const upload = vi.fn(async () => ({ fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', kind: 'file' as const }));
  const queue = vi.fn(async () => { throw new Error('attachment submission response lost'); });
  const sdk = { ...port(), attachmentUploads: { upload, queue } };
  const receipt = deferred<DeliveryState>();
  const sentText = { authorId: '41', randomId: '1', sequence: '1', timestampMs: 1000, text: '后续文本', outgoing: true };
  const sentAttachment = { ...sentText, randomId: '2', sequence: '2', text: '原附言' };
  let history: PrivateMessage[] = [];
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ peerId: '42', topSequence: '2', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  vi.mocked(sdk.getHistory).mockImplementation(async () => ({ messages: history, topSequence: history.at(-1)?.sequence ?? '0' }));
  vi.mocked(sdk.createClientMessageId).mockReturnValueOnce('attachment-id').mockReturnValueOnce('text-id');
  vi.mocked(sdk.queueText).mockResolvedValue(undefined);
  vi.mocked(sdk.getDeliveryState).mockImplementation(async (id) => id === 'attachment-id' ? receipt.promise
    : { state: 'sent', convSeq: '1', randomId: '1', pts: '1' });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.openUser('42');
  service.selectAttachments([new File(['data'], 'notes.txt')]);
  await service.sendAttachment('attachment-id', sentAttachment.text);
  const waiting = service.refreshDelivery();
  await service.sendText(sentText.text);
  history = [sentText];
  const laterPoll = service.refreshDelivery();

  const confirmed: DeliveryState = { state: 'sent', convSeq: '2', randomId: '2', pts: '2' };
  try {
    await vi.waitFor(() => expect(service.getSnapshot().messages).toEqual([sentText]));
    await laterPoll;
    await service.refreshDelivery();
    expect(sdk.getDeliveryState).toHaveBeenCalledTimes(2);
    expect(service.getAttachments()).toMatchObject([{ id: 'attachment-id', stage: 'submit-uncertain' }]);
    expect(service.hasPendingMessages()).toBe(false);
  } finally {
    history = [sentText, sentAttachment];
    receipt.resolve(confirmed);
    await Promise.all([waiting, laterPoll]);
  }
  expect(service.getSnapshot().messages).toEqual([sentText, sentAttachment]);
  expect(service.getAttachments()).toEqual([]);
  expect(upload).toHaveBeenCalledOnce();
  expect(queue).toHaveBeenCalledOnce();
});

it('should reconcile an uncertain private reply without queueing it again', async () => {
  const queueTextReply = vi.fn(async () => { throw new Error('local result unavailable'); });
  const sdk = { ...port(), queueTextReply };
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ peerId: '42', topSequence: '1', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  vi.mocked(sdk.createClientMessageId).mockReturnValue('reply-id');
  vi.mocked(sdk.getDeliveryState).mockResolvedValue({ state: 'sent', convSeq: '9007199254740994', randomId: '2', pts: '3' });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.openUser('42');
  const reply = { conversationId: 'selected', targetSequence: '9007199254740993', preview: '引用原文' };
  await service.sendText('回复正文', reply);
  await service.refreshDelivery();

  expect(queueTextReply).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'reply-id', '9007199254740993', '回复正文');
  expect(sdk.getDeliveryState).toHaveBeenCalledExactlyOnceWith('reply-id');
  expect(sdk.getHistory).toHaveBeenCalledTimes(2);
  expect(service.hasPendingMessages()).toBe(false);
});

it('should resolve a stable opaque conversation link only in the current account dialog pages', async () => {
  vi.stubGlobal('crypto', webcrypto);
  onTestFinished(() => { vi.unstubAllGlobals(); });
  const peerId = '9007199254740993';
  const canonical = `dm:41:${peerId}`;
  const hash = createHash('sha256').update(JSON.stringify(['web-im-conversation-v1', '901', canonical])).digest('hex');
  const token = `conv_${hash}`;
  const sdk = port();
  const row = { peerId, topSequence: '1', readInbox: '0', readOutbox: '0', unread: 1 };
  vi.mocked(sdk.getDialogs).mockResolvedValueOnce({ dialogs: [], nextOffset: 84 })
    .mockResolvedValueOnce({ dialogs: [row], nextOffset: null });
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: peerId, displayName: 'Bob' });
  const historyStarted = deferred<void>();
  const history = deferred<Awaited<ReturnType<PrivateMessagingPort['getHistory']>>>();
  vi.mocked(sdk.getHistory).mockImplementation(() => { historyStarted.resolve(); return history.promise; });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'local-view');
  const opening = service.openConversationLink(token, new AbortController().signal);
  await Promise.race([historyStarted.promise, opening]);
  expect(service.getSnapshot().selectedId).toBeNull();
  history.resolve({ messages: [], topSequence: '1' });
  await expect(opening).resolves.toBe(true);
  expect(vi.mocked(sdk.getDialogs).mock.calls).toEqual([[0, 50], [84, 50]]);
  expect(sdk.getHistory).toHaveBeenCalledExactlyOnceWith(canonical, { limit: 50 });
  expect(await service.getConversationLink('local-view')).toBe(`/im/c/${token}`);

  const unrelatedSdk = port();
  vi.mocked(unrelatedSdk.getDialogs).mockResolvedValue({ dialogs: [row], nextOffset: null });
  const unrelated = new PrivateChatService({ appId: '901', userId: '43', deviceRef: 'device' }, unrelatedSdk, () => 'other-view');
  await expect(unrelated.openConversationLink(token, new AbortController().signal)).resolves.toBe(false);
  expect(unrelatedSdk.verifyPeer).not.toHaveBeenCalled();
  expect(unrelatedSdk.getHistory).not.toHaveBeenCalled();
  expect(unrelated.getSnapshot().selectedId).toBeNull();

  const peerSdk = port();
  vi.mocked(peerSdk.getDialogs).mockResolvedValue({ dialogs: [{ ...row, peerId: '41' }], nextOffset: null });
  vi.mocked(peerSdk.verifyPeer).mockResolvedValue({ userId: '41', displayName: 'Alice' });
  vi.mocked(peerSdk.getHistory).mockResolvedValue({ messages: [], topSequence: '1' });
  const participant = new PrivateChatService({ appId: '901', userId: peerId, deviceRef: 'peer-device' }, peerSdk, () => 'peer-view');
  await expect(participant.openConversationLink(token, new AbortController().signal)).resolves.toBe(true);
  expect(peerSdk.getHistory).toHaveBeenCalledExactlyOnceWith(canonical, { limit: 50 });
  expect(await participant.getConversationLink('peer-view')).toBe(`/im/c/${token}`);
});

it('should discard group history completed after leaving an authorized link and recheck membership on retry', async () => {
  vi.stubGlobal('crypto', webcrypto);
  onTestFinished(() => { vi.unstubAllGlobals(); });
  const groupId = '9007199254740994';
  const key = `chat:${groupId}`;
  const token = 'conv_' + createHash('sha256').update(JSON.stringify(['web-im-conversation-v1', '901', key])).digest('hex');
  const sdk = { ...port(), verifyGroup: vi.fn(async () => ({ groupId, title: '群聊' })) };
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ groupId, topSequence: '1', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  const historyStarted = deferred<void>();
  const history = deferred<Awaited<ReturnType<PrivateMessagingPort['getHistory']>>>();
  vi.mocked(sdk.getHistory).mockImplementation(() => { historyStarted.resolve(); return history.promise; });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'group-view');
  const request = new AbortController();
  const opening = service.openConversationLink(token, request.signal);
  await Promise.race([historyStarted.promise, opening]);
  expect(sdk.verifyGroup).toHaveBeenCalledExactlyOnceWith(groupId);
  request.abort();
  history.resolve({ messages: [], topSequence: '1' });
  await expect(opening).resolves.toBe(false);
  expect(service.getSnapshot().selectedId).toBeNull();

  sdk.verifyGroup.mockRejectedValueOnce(Object.assign(new Error('removed'), { code: 404 }));
  await expect(service.openConversationLink(token, new AbortController().signal)).rejects.toMatchObject({ code: 404 });
  expect(sdk.verifyGroup).toHaveBeenCalledTimes(2);
  expect(sdk.getHistory).toHaveBeenCalledExactlyOnceWith(key, { limit: 50 });
  expect(service.getSnapshot().selectedId).toBeNull();
});

it('should wait past the edit receipt when history still shows an earlier concurrent revision', async () => {
  const target = { authorId: '41', sequence: '9007199254740993', randomId: '-9007199254740994',
    text: '原文', timestampMs: 1_000, editable: true, outgoing: true };
  let current: PrivateMessage = target;
  const sdk = { ...port(), queueTextEdit: vi.fn(async () => {}) };
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [], nextOffset: null });
  vi.mocked(sdk.getHistory).mockImplementation(async () => ({ messages: [current], topSequence: target.sequence }));
  vi.mocked(sdk.createClientMessageId).mockReturnValue('edit-id');
  vi.mocked(sdk.getDeliveryState).mockResolvedValue({
    state: 'sent', convSeq: '9007199254740995', randomId: '5', pts: '13',
  });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'selected');
  await service.openUser('42');
  await service.editText('selected', target, '我的修改');
  current = { ...target, edited: true, editRevision: 1, editAsOf: '9007199254740994', text: '另一台设备较早的修改' };

  await service.refreshDelivery();
  expect(service.getMessageRevision('selected', target)?.stage).toBe('committed');
  expect(service.getSnapshot().messages[0].text).toBe('另一台设备较早的修改');

  current = { ...target, edited: true, editRevision: 3, editAsOf: '9007199254740996', text: '另一台设备更新的修订' };
  await service.refreshDelivery();
  expect(service.getMessageRevision('selected', target)).toBeUndefined();
  expect(service.getSnapshot().messages[0].text).toBe('另一台设备更新的修订');
});

it('should open a group alongside a same-numbered private dialog and discard a pending page when membership is revoked', async () => {
  const groupId = '9007199254740993';
  const sdk = { ...port(), verifyGroup: vi.fn(async () => ({ groupId, title: '研发群' })) };
  const row = { topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 };
  vi.mocked(sdk.getDialogs).mockResolvedValue({
    dialogs: [{ ...row, peerId: groupId }, { ...row, groupId }],
    nextOffset: null,
  } as Awaited<ReturnType<PrivateMessagingPort['getDialogs']>>);
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: groupId, displayName: '联系人' });
  let reference = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'dev_confirmed' }, sdk, () => `conv_${++reference}`);

  await service.loadConversations();
  expect(service.getSnapshot().conversations.map(({ label }) => label)).toEqual(['联系人', '研发群']);
  const group = service.getSnapshot().conversations[1]!;
  const pending = deferred<Awaited<ReturnType<PrivateMessagingPort['getHistory']>>>();
  vi.mocked(sdk.getHistory).mockReturnValue(pending.promise);
  const opening = service.selectConversation(group.id);
  expect(sdk.getHistory).toHaveBeenCalledWith(`chat:${groupId}`, { limit: 50 });
  (service as PrivateChatService & { invalidateGroup(id: string): void }).invalidateGroup(groupId);
  pending.resolve({ messages: [{ authorId: '42', randomId: '5', sequence: '1', text: '失效后才回来的正文', outgoing: false, timestampMs: 1000 }], topSequence: '1' });
  await opening;
  expect(service.getSnapshot()).toEqual({
    conversations: [{ id: 'conv_1', label: '联系人', unread: 0 }],
    selectedId: null, messages: [],
  });
  expect(sdk.markRead).not.toHaveBeenCalled();
});

it('should reject a legacy contact code before querying an authenticated user profile', async () => {
  const sdk = port();
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'dev_confirmed' }, sdk, () => 'conv_opaque');

  await expect(service.openUser('im1_WyI5MDEiLCI0MiJd')).rejects.toThrow('会话标识无效。');

  expect(sdk.verifyPeer).not.toHaveBeenCalled();
  expect(sdk.getHistory).not.toHaveBeenCalled();
  expect(service.getSnapshot().selectedId).toBeNull();
});

it('should_open_a_verified_contact_using_full_width_private_coordinates', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '9007199254740993', displayName: 'Bob' });
  const message = { authorId: '9007199254740993', randomId: '9223372036854775806', sequence: '9007199254740995', text: '你好', outgoing: false, timestampMs: 1000 };
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [message], topSequence: message.sequence });
  const scope = { appId: '901', userId: '9007199254740992', deviceRef: 'dev_confirmed' };
  const service = new PrivateChatService(scope, sdk, () => 'conv_opaque');
  // when
  await service.openUser('9007199254740993');
  // then
  expect(sdk.verifyPeer).toHaveBeenCalledWith('9007199254740993');
  expect(sdk.getHistory).toHaveBeenCalledWith('dm:9007199254740992:9007199254740993', { limit: 50 });
  expect(service.getSnapshot()).toEqual({ conversations: [{ id: 'conv_opaque', label: 'Bob', unread: 0 }], selectedId: 'conv_opaque', messages: [message] });
});

it('should discard a stale profile failure after switching away and back to the same conversation', async () => {
  const sdk = port();
  const peerId = '9007199254740993';
  let rejectOldRead!: (reason: Error) => void;
  const oldRead = new Promise<never>((_, reject) => { rejectOldRead = reject; });
  const profile = { userId: peerId, displayName: 'Bob', username: 'bob0000000000042' };
  vi.mocked(sdk.verifyPeer).mockResolvedValue(profile);
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'local-profile');
  await service.openUser(peerId);
  vi.mocked(sdk.verifyPeer).mockReturnValueOnce(oldRead);
  const oldProfile = service.readSelectedPeerProfile('local-profile');
  service.clearSelection();
  await expect(service.readSelectedPeerProfile('local-profile')).resolves.toBeNull();
  await service.selectConversation('local-profile');
  const oldResult = expect(oldProfile).resolves.toBeNull();
  rejectOldRead(new Error('old profile request failed'));
  await oldResult;
  await expect(service.readSelectedPeerProfile('local-profile')).resolves.toEqual({
    displayName: profile.displayName, username: profile.username,
  });
  expect(vi.mocked(sdk.verifyPeer).mock.calls).toEqual([[peerId], [peerId], [peerId]]);
});

it('should keep the verified nickname when an earlier dialog refresh finishes later', async () => {
  const sdk = port();
  const delayedPeer = deferred<{ userId: string; displayName: string }>();
  const refreshStarted = deferred<void>();
  let displayName = 'Bob';
  vi.mocked(sdk.verifyPeer).mockImplementation((userId) => {
    if (userId === '42') return Promise.resolve({ userId, displayName, username: 'bob0000000000042' });
    refreshStarted.resolve(undefined);
    return delayedPeer.promise;
  });
  vi.mocked(sdk.getHistory).mockResolvedValue({ topSequence: '0', messages: [] });
  vi.mocked(sdk.getDialogs).mockResolvedValue({
    dialogs: ['42', '43'].map((peerId) => ({ peerId, topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 })),
    nextOffset: null,
  });
  let references = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => `conversation-${++references}`);
  await service.openUser('42');
  const refresh = service.loadConversations();
  await refreshStarted.promise;

  displayName = 'Bobby';
  const newest = await service.readSelectedPeerProfile('conversation-1');
  expect(newest).toEqual({ displayName: 'Bobby', username: 'bob0000000000042' });
  delayedPeer.resolve({ userId: '43', displayName: 'Carol' });
  await refresh;

  expect(service.getSnapshot().selectedId).toBe('conversation-1');
  expect(service.getSnapshot().conversations).toEqual([
    { id: 'conversation-1', label: 'Bobby', username: 'bob0000000000042', unread: 0 },
    { id: 'conversation-2', label: 'Carol', unread: 0 },
  ]);
  expect(sdk.getHistory).toHaveBeenCalledTimes(1);
});

it('should_reject_a_profile_that_does_not_match_the_requested_contact', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '43', displayName: 'Unexpected user' });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'dev_confirmed' }, sdk, () => 'conv_opaque');
  // when / then
  await expect(service.openUser('42')).rejects.toThrow('联系人身份不匹配。');
  expect(sdk.getHistory).not.toHaveBeenCalled();
  expect(service.getSnapshot()).toEqual({ conversations: [], selectedId: null, messages: [] });
});

it('should_keep_a_delayed_rejection_and_pending_state_with_the_original_conversation', async () => {
  // given
  const sdk = port();
  const receipt = deferred<DeliveryState>();
  vi.mocked(sdk.verifyPeer).mockImplementation(async (userId) => ({ userId, displayName: userId }));
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  vi.mocked(sdk.createClientMessageId).mockReturnValue('stable-send');
  vi.mocked(sdk.queueText).mockResolvedValue(undefined);
  vi.mocked(sdk.getDeliveryState).mockReturnValue(receipt.promise);
  let reference = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => `conv_${++reference}`);
  await service.openUser('42');
  const original = service.getSnapshot().selectedId!;
  await service.sendText('原会话待发消息');
  expect(service.hasPendingMessages()).toBe(true);
  expect(service.takeFailedMessage('stable-send')).toBeUndefined();
  const checking = service.refreshDelivery();

  // when: the final outcome arrives while a different private conversation is open.
  await service.openUser('43');
  expect(service.hasPendingMessages()).toBe(false);
  receipt.resolve({ state: 'rejected', code: 404 });
  await checking;

  // then
  expect(service.getFailedMessages()).toEqual([]);
  expect(service.takeFailedMessage('stable-send')).toBeUndefined();
  await service.selectConversation(original);
  expect(service.hasPendingMessages()).toBe(false);
  expect(service.getFailedMessages()).toEqual([{ id: 'stable-send', text: '原会话待发消息', code: 404 }]);
  expect(sdk.queueText).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'stable-send', '原会话待发消息');
  service.dispose();
  expect(service.getFailedMessages()).toEqual([]);
});

it('should_reopen_an_existing_contact_without_duplicating_its_conversation', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  let reference = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'dev_confirmed' }, sdk, () => `conv_${++reference}`);
  await service.openUser('42');
  const original = service.getSnapshot().selectedId;
  // when
  await service.openUser('42');
  // then
  expect(service.getSnapshot()).toEqual({ conversations: [{ id: original, label: 'Bob', unread: 0 }], selectedId: original, messages: [] });
});

it('should_resolve_an_opaque_conversation_reference_to_its_verified_peer', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockImplementation(async (userId) => ({ userId, displayName: userId === '42' ? 'Bob' : 'Carol' }));
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  let reference = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'dev_confirmed' }, sdk, () => `conv_${++reference}`);
  await service.openUser('42');
  const bob = service.getSnapshot().selectedId!;
  await service.openUser('43');
  // when
  await service.selectConversation(bob);
  // then
  expect(sdk.getHistory).toHaveBeenLastCalledWith('dm:41:42', { limit: 50 });
  expect(service.getSnapshot().selectedId).toBe(bob);
});

it('should_ignore_late_history_after_the_user_selects_another_conversation', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockImplementation(async (userId) => ({ userId, displayName: userId }));
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  let reference = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'dev_confirmed' }, sdk, () => `conv_${++reference}`);
  await service.openUser('42');
  const bob = service.getSnapshot().selectedId!;
  await service.openUser('43');
  const carol = service.getSnapshot().selectedId!;
  const late = deferred<{ messages: []; topSequence: string }>();
  const message = { authorId: '43', randomId: '2', sequence: '2', text: 'Carol', outgoing: false, timestampMs: 1000 };
  vi.mocked(sdk.getHistory).mockImplementationOnce(() => late.promise).mockResolvedValueOnce({ messages: [message], topSequence: '2' });
  const previous = service.selectConversation(bob);
  // when
  await service.selectConversation(carol);
  late.resolve({ messages: [], topSequence: '0' });
  await previous;
  // then
  expect(service.getSnapshot().selectedId).toBe(carol);
  expect(service.getSnapshot().messages).toEqual([message]);
});

it('should_notify_subscribed_views_without_exposing_protocol_routes', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [], topSequence: '0' });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'dev_confirmed' }, sdk, () => 'conv_opaque');
  const notify = vi.fn();
  const unsubscribe = service.subscribe(notify);
  // when
  await service.openUser('42');
  unsubscribe();
  await service.selectConversation('conv_opaque');
  // then
  expect(notify).toHaveBeenCalledOnce();
  expect(service.getSnapshot().conversations[0].id).toBe('conv_opaque');
});

it('should_clear_account_data_and_discard_history_that_arrives_after_disposal', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  const started = deferred<void>();
  const history = deferred<{ messages: []; topSequence: string }>();
  vi.mocked(sdk.getHistory).mockImplementation(() => { started.resolve(); return history.promise; });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'dev_confirmed' }, sdk, () => 'conv_opaque');
  const opening = service.openUser('42');
  await started.promise;
  // when
  service.dispose();
  history.resolve({ messages: [], topSequence: '0' });
  await opening;
  // then
  expect(service.getSnapshot()).toEqual({ conversations: [], selectedId: null, messages: [] });
});

it('should_load_server_dialogs_with_their_real_unread_counts', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ peerId: '42', topSequence: '9007199254740997', readInbox: '9007199254740993', readOutbox: '9007199254740995', unread: 3 }], nextOffset: null });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'dev_confirmed' }, sdk, () => 'conv_opaque');
  // when
  await service.loadConversations();
  // then
  expect(sdk.getDialogs).toHaveBeenCalledWith(0, 50);
  expect(service.getSnapshot()).toEqual({ conversations: [{ id: 'conv_opaque', label: 'Bob', unread: 3 }], selectedId: null, messages: [] });
});

it('should_refresh_the_expanded_dialog_window_after_a_coalesced_continuation', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockImplementation(async (userId) => ({ userId, displayName: 'User ' + userId }));
  const first = { peerId: '42', topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 };
  const second = { ...first, peerId: '43' };
  const continued = deferred<{ dialogs: typeof second[]; nextOffset: null }>();
  const later = vi.fn().mockImplementationOnce(() => continued.promise)
    .mockResolvedValueOnce({ dialogs: [{ ...second, unread: 3 }], nextOffset: null });
  vi.mocked(sdk.getDialogs).mockImplementation(async (offset) => offset === 0
    ? { dialogs: [first], nextOffset: 73 }
    : later());
  let references = 0;
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'conv_' + ++references);
  await service.loadConversations();

  // when
  const loading = service.loadMoreConversations();
  expect(service.loadMoreConversations()).toBe(loading);
  const refresh = service.refresh();
  continued.resolve({ dialogs: [second], nextOffset: null });
  await Promise.all([loading, refresh]);

  // then
  expect(vi.mocked(sdk.getDialogs).mock.calls).toEqual([[0, 50], [73, 50], [0, 50], [73, 50]]);
  expect(service.getSnapshot().conversations).toEqual([
    { id: 'conv_1', label: 'User 42', unread: 0 },
    { id: 'conv_2', label: 'User 43', unread: 3 },
  ]);
  expect(service.hasMoreConversations()).toBe(false);
});

it('should_display_history_in_server_sequence_order_when_a_discovered_user_is_opened', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob', username: 'bob0000000000042' });
  const first = { authorId: '41', randomId: '1', sequence: '9007199254740993', text: 'First', outgoing: true, timestampMs: 1000 };
  const second = { authorId: '42', randomId: '2', sequence: '9007199254740994', text: 'Second', outgoing: false, timestampMs: 2000 };
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [second, first], topSequence: second.sequence });
  const service = new PrivateChatService({ appId: '901', userId: '41', deviceRef: 'device' }, sdk, () => 'conv_opaque');
  // when
  await service.openUser('42');
  // then
  expect(service.getSnapshot().messages).toEqual([first, second]);
  await service.selectConversation('conv_opaque');
  expect(service.getSnapshot().messages).toEqual([first, second]);
});

it('should_prepend_earlier_history_using_the_exact_oldest_cursor_and_deduplicate_overlapping_messages', async () => {
  // given
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({ userId: '42', displayName: 'Bob' });
  const first = { authorId: '42', randomId: '1', sequence: '9007199254740995', text: 'Earlier', outgoing: false, timestampMs: 1000 };
  const second = { ...first, randomId: '2', sequence: '9007199254740997', text: 'Middle' };
  const third = { ...first, randomId: '3', sequence: '9007199254740998', text: 'Latest' };
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({ messages: [third,second],topSequence: third.sequence })
    .mockResolvedValueOnce({ messages: [second,first],topSequence: third.sequence });
  const service = new PrivateChatService({appId:'901',userId:'41',deviceRef:'device'},sdk,()=> 'conv_opaque');
  await service.openUser('42');
  // when
  await service.loadOlder();
  // then
  expect(sdk.getHistory).toHaveBeenLastCalledWith('dm:41:42',{before:'9007199254740997',limit:50});
  expect(service.getSnapshot().messages).toEqual([first,second,third]);
});

it('should_stop_requesting_earlier_history_when_the_sdk_confirms_the_beginning', async () => {
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({userId:'42',displayName:'Bob'});
  const message = {authorId:'42',randomId:'2',sequence:'2',text:'Retained',outgoing:false,timestampMs:1000};
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({messages:[message],topSequence:'2'}).mockResolvedValue({messages:[],topSequence:'2'});
  const service = new PrivateChatService({appId:'901',userId:'41',deviceRef:'device'},sdk,()=> 'conv_opaque');
  await service.openUser('42');
  await service.loadOlder();
  // when
  await service.loadOlder();
  // then
  expect(sdk.getHistory).toHaveBeenCalledTimes(2);
  expect(service.getSnapshot().messages).toEqual([message]);
});

it('should_refresh_the_loaded_history_window_without_dropping_earlier_messages_or_retaining_old_message_text', async () => {
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({userId:'42',displayName:'Bob'});
  vi.mocked(sdk.getDialogs).mockResolvedValue({dialogs:[{peerId:'42',topSequence:'5',readInbox:'0',readOutbox:'0',unread:5}],nextOffset:null});
  const message = (sequence: string,text=sequence) => ({authorId:'42',randomId:sequence,sequence,text,outgoing:false,timestampMs:1000});
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({messages:[message('3'),message('4')],topSequence:'4'})
    .mockResolvedValueOnce({messages:[message('1'),message('2')],topSequence:'4'})
    .mockResolvedValueOnce({messages:[message('4','Edited'),message('5')],topSequence:'5'})
    .mockResolvedValueOnce({messages:[message('1'),message('2'),message('3')],topSequence:'5'});
  const service = new PrivateChatService({appId:'901',userId:'41',deviceRef:'device'},sdk,()=> 'conv_opaque');
  await service.openUser('42'); await service.loadOlder();
  // when
  await service.refresh();
  // then
  expect(service.getSnapshot().messages).toEqual([message('1'),message('2'),message('3'),message('4','Edited'),message('5')]);
  expect(sdk.getHistory).toHaveBeenLastCalledWith('dm:41:42',{before:'4',limit:50});
});

it('should_coalesce_repeated_earlier_history_requests_until_the_current_fetch_finishes', async () => {
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({userId:'42',displayName:'Bob'});
  vi.mocked(sdk.getHistory).mockResolvedValue({messages:[{authorId:'42',randomId:'3',sequence:'3',text:'Latest',outgoing:false,timestampMs:1000}],topSequence:'3'});
  const service = new PrivateChatService({appId:'901',userId:'41',deviceRef:'device'},sdk,()=> 'conv_opaque');
  await service.openUser('42');
  const started = deferred<void>();
  const gate = deferred<{messages:[];topSequence:string}>();
  vi.mocked(sdk.getHistory).mockImplementation(() => { started.resolve(); return gate.promise; });
  const first = service.loadOlder();
  const second = service.loadOlder();
  await started.promise;
  try { expect(sdk.getHistory).toHaveBeenCalledTimes(2); }
  finally { gate.resolve({messages:[],topSequence:'3'}); await Promise.all([first,second]); }
});

it('should_not_start_a_deferred_earlier_history_fetch_after_the_account_is_disposed', async () => {
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({userId:'42',displayName:'Bob'});
  vi.mocked(sdk.getHistory).mockResolvedValue({messages:[{authorId:'42',randomId:'3',sequence:'3',text:'Latest',outgoing:false,timestampMs:1000}],topSequence:'3'});
  const service = new PrivateChatService({appId:'901',userId:'41',deviceRef:'device'},sdk,()=> 'conv_opaque');
  await service.openUser('42');
  const pending = service.loadOlder();
  service.dispose();
  await pending;
  expect(sdk.getHistory).toHaveBeenCalledTimes(1);
  expect(service.getSnapshot()).toEqual({conversations:[],selectedId:null,messages:[]});
});

it.each(['switch','dispose'] as const)('should_discard_late_earlier_history_after_account_view_invalidation: %s', async (action) => {
  const sdk = port();
  vi.mocked(sdk.verifyPeer).mockImplementation(async(userId)=>({userId,displayName:userId==='42'?'Bob':'Carol'}));
  const message = (authorId:string,sequence:string,text:string) => ({authorId,sequence,randomId:sequence,text,outgoing:false,timestampMs:1000});
  vi.mocked(sdk.getHistory).mockResolvedValue({messages:[message('42','3','Bob latest')],topSequence:'3'});
  let reference=0;
  const service=new PrivateChatService({appId:'901',userId:'41',deviceRef:'device'},sdk,()=>`conv_${++reference}`);
  await service.openUser('42');
  const started=deferred<void>(), gate=deferred<{messages:ReturnType<typeof message>[];topSequence:string}>();
  vi.mocked(sdk.getHistory).mockImplementation(async(_key,query)=>{
    if(query.before){started.resolve();return gate.promise;}
    return {messages:[message('43','1','Carol')],topSequence:'1'};
  });
  const pending=service.loadOlder(); await started.promise;
  if(action==='switch') await service.openUser('43'); else service.dispose();
  gate.resolve({messages:[message('42','1','Bob earlier')],topSequence:'3'}); await pending;
  expect(service.getSnapshot().messages).toEqual(action==='switch'?[message('43','1','Carol')]:[]);
  expect(service.isLoadingOlder()).toBe(false);
});

it('should_retry_an_earlier_history_read_after_a_transient_sdk_error_without_losing_the_current_page', async()=>{
  const sdk=port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({userId:'42',displayName:'Bob'});
  const latest={authorId:'42',randomId:'3',sequence:'3',text:'Latest',outgoing:false,timestampMs:1000};
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({messages:[latest],topSequence:'3'}).mockRejectedValueOnce(new Error('temporary SDK failure'))
    .mockResolvedValueOnce({messages:[{...latest,randomId:'1',sequence:'1',text:'Earlier'}],topSequence:'3'});
  const service=new PrivateChatService({appId:'901',userId:'41',deviceRef:'device'},sdk,()=> 'conv_opaque');
  await service.openUser('42');
  await expect(service.loadOlder()).rejects.toThrow('temporary SDK failure');
  expect(service.getSnapshot().messages).toEqual([latest]); expect(service.isLoadingOlder()).toBe(false); expect(service.canLoadOlder()).toBe(true);
  await service.loadOlder();
  expect(service.getSnapshot().messages.map(message=>message.text)).toEqual(['Earlier','Latest']);
});

it('should_repeat_a_refresh_with_the_new_loaded_window_when_paging_finishes_during_the_refresh',async()=>{
  const sdk=port();
  vi.mocked(sdk.verifyPeer).mockResolvedValue({userId:'42',displayName:'Bob'});
  vi.mocked(sdk.getDialogs).mockResolvedValue({dialogs:[{peerId:'42',topSequence:'5',readInbox:'0',readOutbox:'0',unread:5}],nextOffset:null});
  const message=(sequence:string)=>({authorId:'42',randomId:sequence,sequence,text:sequence,outgoing:false,timestampMs:1000});
  vi.mocked(sdk.getHistory).mockResolvedValue({messages:[message('3'),message('4')],topSequence:'4'});
  const service=new PrivateChatService({appId:'901',userId:'41',deviceRef:'device'},sdk,()=> 'conv_opaque');
  await service.openUser('42');
  const started=deferred<void>(), gate=deferred<{messages:ReturnType<typeof message>[];topSequence:string}>();
  let waiting=true;
  vi.mocked(sdk.getHistory).mockImplementation(async(_key,query)=>{
    if(query.before) return {messages:[message('1'),message('2')],topSequence:'5'};
    if(waiting){waiting=false;started.resolve();return gate.promise;}
    return {messages:[message('3'),message('4'),message('5')],topSequence:'5'};
  });
  const refresh=service.refresh();await started.promise;
  await service.loadOlder();
  gate.resolve({messages:[message('3'),message('4'),message('5')],topSequence:'5'}); await refresh;
  expect(service.getSnapshot().messages.map(message=>message.sequence)).toEqual(['1','2','3','4','5']);
});
