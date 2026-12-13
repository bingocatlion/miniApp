import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { StrictMode } from 'react';
import { expect, it, vi, onTestFinished } from 'vitest';
import { PrivateChatWorkspace } from './PrivateChatWorkspace';
import type { GroupInvalidation, IncomingMessageNotice, PrivateMessage, PrivateMessagingPort } from './contracts';
import { groupCreationKey, saveGroupCreation } from './groupCreation';
import type { BrowserCallAccess } from '../sdk/browserCallAccess';
import { BrowserRelayCall } from '../sdk/browserRelayCall';

/** Fakes only the public SDK boundary with two authenticated, empty private dialogs. */
function messaging(): PrivateMessagingPort {
  return {
    searchUsers: vi.fn(async () => { throw new Error('unexpected search'); }),
    verifyPeer: vi.fn(async (userId) => ({ userId, displayName: userId === '42' ? 'Bob' : 'Carol' })),
    getDialogs: vi.fn(async () => ({ dialogs: ['42', '43'].map((peerId) => ({ peerId, topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 })), nextOffset: null })),
    getHistory: vi.fn(async () => ({ messages: [], topSequence: '0' })),
    createClientMessageId: vi.fn(() => 'test-message'), queueText: vi.fn(async () => {}),
    getDeliveryState: vi.fn(async () => null), markRead: vi.fn(async () => {}),
    subscribeChanges: vi.fn(() => () => {}),
  };
}

/** Provides the browser's dialog methods in jsdom for call UI tests. */
function enableCallDialog(): void {
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  Object.defineProperty(HTMLDialogElement.prototype, 'close', { configurable: true, value: function (this: HTMLDialogElement) { this.removeAttribute('open'); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).close;
  });
}

it('should scope the call device picker to the selected private peer and ignore late results after dismissal', async () => {
  const scope = { appId: '901', userId: '41', deviceRef: 'dev_40' };
  const device = { appId: '901', accountId: '42', deviceId: '9007199254740993', deviceName: 'Bob 的浏览器', relayOnly: true };
  let finishLookup!: (devices: readonly typeof device[]) => void;
  const calls = {
    listen: vi.fn(() => () => {}),
    listDevices: vi.fn<BrowserCallAccess['listDevices']>().mockImplementationOnce(() => new Promise((resolve) => { finishLookup = resolve; }))
      .mockResolvedValue([device, { ...device, accountId: '43', deviceName: '另一个账号' }]),
    openCall: vi.fn<BrowserCallAccess['openCall']>(),
  };
  enableCallDialog();
  render(<PrivateChatWorkspace scope={scope} port={messaging()} calls={calls} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const opener = await screen.findByRole('button', { name: '发起通话' });
  opener.focus();
  fireEvent.click(opener);
  const dialog = within(screen.getByRole('dialog', { name: '发起通话' }));
  expect(calls.listDevices).toHaveBeenCalledWith('42');
  fireEvent.click(dialog.getByRole('button', { name: '取消' }));
  await act(() => finishLookup([device]));
  expect(screen.queryByRole('dialog', { name: '发起通话' })).toBeNull();
  expect(opener).toHaveFocus();
  fireEvent.click(opener);
  expect(await screen.findByRole('radio', { name: 'Bob 的浏览器' })).toBeChecked();
  expect(screen.queryByText('另一个账号')).toBeNull();
  expect(calls.openCall).not.toHaveBeenCalled();
});

it('should free an outgoing handle that arrives after cancellation without requesting media', async () => {
  enableCallDialog();
  const scope = { appId: '901', userId: '41', deviceRef: 'dev_40' };
  const device = { appId: '901', accountId: '42', deviceId: '9007199254740993', deviceName: 'Bob 的浏览器', relayOnly: true };
  const second = { ...device, deviceId: '9007199254740995', deviceName: 'Bob 的手机' };
  const wire = { invite: vi.fn(), answer: vi.fn(), sendIce: vi.fn(), reject: vi.fn(), hangup: vi.fn(), free: vi.fn() };
  const grant = vi.fn();
  let finishOpening!: () => void;
  const calls = {
    listen: vi.fn(() => () => {}), listDevices: vi.fn(async () => [device, second]),
    openCall: vi.fn<BrowserCallAccess['openCall']>((callId, peer, events) => new Promise((resolve) => {
      finishOpening = () => resolve(new BrowserRelayCall({
        callId, local: { appId: '901', accountId: '41', deviceId: '40' }, remote: peer, wire,
        cipher: { seal: vi.fn(), open: vi.fn() }, getGrant: grant, ...events,
      }));
    })),
  };
  render(<PrivateChatWorkspace scope={scope} port={messaging()} calls={calls} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  fireEvent.click(screen.getByRole('button', { name: '发起通话' }));
  fireEvent.click(await screen.findByRole('radio', { name: 'Bob 的手机' }));
  fireEvent.click(screen.getByRole('button', { name: '语音通话' }));
  expect(calls.openCall).toHaveBeenCalledWith(expect.any(String), second, expect.any(Object));
  fireEvent.click(await screen.findByRole('button', { name: '挂断' }));
  await act(() => finishOpening());
  expect(wire.free).toHaveBeenCalledOnce();
  expect(wire.invite).not.toHaveBeenCalled();
  expect(grant).not.toHaveBeenCalled();
  expect(screen.queryByRole('dialog')).toBeNull();
});

it('should only show an incoming call after the device cipher authenticates the offer', async () => {
  enableCallDialog();
  const scope = { appId: '901', userId: '41', deviceRef: 'dev_40' };
  const offer = { kind: 'signal', signalType: 'offer', callId: 'unverified-call', appId: scope.appId,
    senderAccountId: '42', senderDeviceId: '9007199254740993', targetAccountId: scope.userId, targetDeviceId: '40',
    encryptedSignal: new Uint8Array([1]), createdAt: String(Date.now()) } as const;
  let failVerification!: (error: Error) => void;
  const decrypt = vi.fn().mockReturnValueOnce(new Promise((_, reject) => { failVerification = reject; }))
    .mockResolvedValue({ kind: 'offer', sdp: 'verified-remote-offer' });
  const grant = vi.fn();
  const wire = { invite: vi.fn(), answer: vi.fn(), sendIce: vi.fn(), reject: vi.fn(), hangup: vi.fn(), free: vi.fn() };
  const port = messaging();
  let listener!: Parameters<BrowserCallAccess['listen']>[0];
  const calls: BrowserCallAccess = {
    listen(handlers) { listener = handlers; return () => {}; },
    listDevices: vi.fn(),
    async openCall(id, peer, events) {
      return new BrowserRelayCall({ callId: id, local: { appId: scope.appId, accountId: scope.userId, deviceId: '40' },
        remote: peer, wire, cipher: { seal: vi.fn(), open: decrypt }, getGrant: grant, ...events });
    },
  };
  render(<PrivateChatWorkspace scope={scope} port={port} calls={calls} onLogout={async () => {}} />);
  await screen.findByRole('button', { name: /Bob/ });
  const earlierLookups = vi.mocked(port.verifyPeer).mock.calls.length;
  const signal = new AbortController().signal;
  let pending!: Promise<boolean>;
  await act(async () => { pending = listener.onEvent(offer, signal); });
  expect(screen.queryByRole('dialog', { name: '来电' })).toBeNull();
  expect(port.verifyPeer).toHaveBeenCalledTimes(earlierLookups);
  expect(grant).not.toHaveBeenCalled();
  expect(decrypt).toHaveBeenCalledWith(offer.encryptedSignal, {
    callId: offer.callId,
    sender: { appId: scope.appId, accountId: '42', deviceId: offer.senderDeviceId },
    recipient: { appId: scope.appId, accountId: scope.userId, deviceId: '40' },
  }, 'offer');
  await act(async () => {
    failVerification(new Error('Invalid offer authentication'));
    expect(await pending).toBe(false);
  });
  expect(screen.queryByRole('dialog', { name: '来电' })).toBeNull();
  expect(wire.free).toHaveBeenCalledOnce();
  expect(wire.reject).not.toHaveBeenCalled();
  expect(wire.hangup).not.toHaveBeenCalled();
  let finishVerification!: (result: { kind: 'offer'; sdp: string }) => void;
  decrypt.mockReturnValueOnce(new Promise((resolve) => { finishVerification = resolve; }));
  const withdrawn = { ...offer, callId: 'withdrawn-during-verification' };
  await act(async () => { pending = listener.onEvent(withdrawn, signal); });
  await act(async () => {
    expect(await listener.onEvent({ kind: 'terminal', callId: withdrawn.callId, state: 'ended' }, signal)).toBe(true);
    finishVerification({ kind: 'offer', sdp: 'late-offer' });
    expect(await pending).toBe(false);
  });
  expect(screen.queryByRole('dialog', { name: '来电' })).toBeNull();
  expect(screen.queryByText('对方已结束通话。')).toBeNull();
  expect(wire.free).toHaveBeenCalledTimes(2);
  await act(async () => expect(await listener.onEvent({ ...offer, callId: 'verified-call' }, signal)).toBe(false));
  expect(screen.getByRole('dialog', { name: '来电' })).toBeVisible();
  expect(grant).not.toHaveBeenCalled();
});

it('should keep a device-bound incoming invitation pending until rejection and dismiss a later withdrawn offer', async () => {
  enableCallDialog();
  const scope = { appId: '901', userId: '41', deviceRef: 'dev_40' };
  const callId = 'offline-call';
  const offer = { kind: 'signal', signalType: 'offer', callId, appId: '901',
    senderAccountId: '42', senderDeviceId: '9007199254740993', targetAccountId: '41', targetDeviceId: '40',
    encryptedSignal: new Uint8Array([1]), createdAt: String(Date.now()) } as const;
  const wire = { invite: vi.fn(), answer: vi.fn(), sendIce: vi.fn(), reject: vi.fn(async () => {}), hangup: vi.fn(), free: vi.fn() };
  const grant = vi.fn();
  const decrypt = vi.fn(async () => ({ kind: 'offer' as const, sdp: 'verified-offer' }));
  let listener: Parameters<BrowserCallAccess['listen']>[0] | undefined;
  const calls = {
    listen: vi.fn<BrowserCallAccess['listen']>((handlers) => { listener = handlers; return () => { listener = undefined; }; }),
    listDevices: vi.fn(),
    openCall: vi.fn<BrowserCallAccess['openCall']>(async (id, peer, events) => new BrowserRelayCall({
      callId: id, local: { appId: '901', accountId: '41', deviceId: '40' }, remote: peer, wire,
      cipher: { seal: vi.fn(), open: decrypt }, getGrant: grant, ...events,
    })),
  };
  render(<PrivateChatWorkspace scope={scope} port={messaging()} calls={calls} onLogout={async () => {}} />);
  const signal = new AbortController().signal;
  await waitFor(() => expect(listener).toBeDefined());
  await act(async () => expect(await listener!.onEvent({ ...offer, targetDeviceId: '90' }, signal)).toBe(false));
  expect(screen.queryByRole('dialog')).toBeNull();
  await act(async () => expect(await listener!.onEvent(offer, signal)).toBe(false));
  expect(screen.getByRole('dialog', { name: '来电' })).toBeVisible();
  expect(screen.getByText('Bob', { selector: 'dialog bdi' })).toBeVisible();
  expect(calls.openCall).toHaveBeenCalledOnce();
  await act(async () => expect(await listener!.onEvent(offer, signal)).toBe(false));
  expect(decrypt).toHaveBeenCalledOnce();
  fireEvent.click(screen.getByRole('button', { name: '拒接' }));
  await waitFor(() => expect(wire.free).toHaveBeenCalledOnce());
  expect(calls.openCall).toHaveBeenCalledWith(callId, { appId: '901', accountId: '42', deviceId: '9007199254740993' }, expect.any(Object));
  expect(calls.openCall).toHaveBeenCalledOnce();
  expect(wire.reject).toHaveBeenCalledOnce();
  expect(grant).not.toHaveBeenCalled();
  await act(async () => expect(await listener!.onEvent(offer, signal)).toBe(true));
  const missed = { ...offer, callId: 'withdrawn-call' };
  await act(async () => expect(await listener!.onEvent(missed, signal)).toBe(false));
  expect(screen.getByRole('dialog', { name: '来电' })).toBeVisible();
  await act(async () => expect(await listener!.onEvent({ kind: 'terminal', callId: missed.callId, state: 'ended' }, signal)).toBe(true));
  expect(screen.queryByRole('dialog')).toBeNull();
  await act(async () => expect(await listener!.onEvent(missed, signal)).toBe(true));
  expect(screen.queryByRole('dialog')).toBeNull();
});

it('should keep room for a different ICE candidate when the pending call receives many copies of the first', async () => {
  enableCallDialog();
  const scope = { appId: '901', userId: '41', deviceRef: 'dev_40' };
  const offer = { kind: 'signal', signalType: 'offer', callId: 'early-ice', appId: scope.appId,
    senderAccountId: '42', senderDeviceId: '9007199254740993', targetAccountId: scope.userId, targetDeviceId: '40',
    encryptedSignal: new Uint8Array([1]), createdAt: '1800000000000' } as const;
  const firstIce = { ...offer, signalType: 'ice', encryptedSignal: new Uint8Array([2]) } as const;
  const secondIce = { ...firstIce, encryptedSignal: new Uint8Array([3]) };
  const wire = { invite: vi.fn(), answer: vi.fn(), sendIce: vi.fn(), reject: vi.fn(), hangup: vi.fn(), free: vi.fn() };
  let listener!: Parameters<BrowserCallAccess['listen']>[0];
  let controller!: BrowserRelayCall;
  const calls: BrowserCallAccess = {
    listen(handlers) { listener = handlers; return () => {}; },
    listDevices: vi.fn(),
    async openCall(id, peer, events) {
      controller = new BrowserRelayCall({ callId: id, local: { appId: scope.appId, accountId: scope.userId, deviceId: '40' },
        remote: peer, wire, cipher: { seal: vi.fn(), open: async () => ({ kind: 'offer', sdp: 'verified-offer' }) },
        getGrant: vi.fn(), ...events });
      vi.spyOn(controller, 'accept').mockResolvedValue(undefined);
      vi.spyOn(controller, 'receive').mockResolvedValue(true);
      return controller;
    },
  };
  render(<PrivateChatWorkspace scope={scope} port={messaging()} calls={calls} onLogout={async () => {}} />);
  const signal = new AbortController().signal;
  await act(async () => {
    expect(await listener.onEvent(offer, signal)).toBe(false);
    for (let retry = 0; retry <= 128; retry++) {
      const replay = { ...firstIce, encryptedSignal: firstIce.encryptedSignal.slice(), createdAt: String(1_800_000_000_000 + retry) };
      expect(await listener.onEvent(replay, signal)).toBe(false);
    }
    expect(await listener.onEvent(secondIce, signal)).toBe(false);
  });
  fireEvent.click(screen.getByRole('button', { name: '接听' }));
  await waitFor(() => expect(controller?.accept).toHaveBeenCalledOnce());
  expect(vi.mocked(controller.receive).mock.calls.map(([event]) => event.kind === 'signal' && event.encryptedSignal[0]))
    .toEqual([2, 3]);
});

it('should show the verified account and check this device again when opening its details', async () => {
  // given
  const scope = { appId: '901', userId: '41', deviceRef: 'account-device' };
  const port = messaging();
  vi.mocked(port.verifyPeer).mockResolvedValue({ userId: '41', displayName: '账号甲', username: 'a123456789012345' });
  const expiresAt = '2099-01-01T12:00:00.000Z';
  const readCurrentDevice = vi.fn().mockRejectedValueOnce(new Error('raw credential must stay hidden')).mockResolvedValue({ expiresAt });
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  Object.defineProperty(HTMLDialogElement.prototype, 'close', { configurable: true, value: function (this: HTMLDialogElement) { this.removeAttribute('open'); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).close;
  });
  render(<PrivateChatWorkspace scope={scope} port={port} readCurrentDevice={readCurrentDevice} onLogout={async () => {}} />);
  const open = await screen.findByRole('button', { name: '账号与设备' });
  expect(readCurrentDevice).not.toHaveBeenCalled();

  // when
  fireEvent.click(open);

  // then
  const dialog = within(screen.getByRole('dialog', { name: '账号与设备' }));
  expect(dialog.getByText('账号甲')).toBeVisible();
  expect(dialog.getByText('a123456789012345')).toBeVisible();
  expect(await dialog.findByRole('alert')).toHaveTextContent('暂时无法核验此设备，请重试。');
  expect(dialog.queryByText(/raw credential/)).toBeNull();
  fireEvent.click(dialog.getByRole('button', { name: '重新核验' }));
  await dialog.findByText('授权有效');
  expect(dialog.getByText('有效期至').nextElementSibling?.querySelector('time')).toHaveAttribute('datetime', expiresAt);
  expect(readCurrentDevice).toHaveBeenCalledTimes(2);
  fireEvent.click(dialog.getByRole('button', { name: '关闭' }));
  expect(screen.queryByRole('dialog', { name: '账号与设备' })).toBeNull();
  expect(open).toHaveFocus();
});

it.each([
  ['replacement', '所选设备的登记已更新，请选择当前记录后重新确认退出。'],
  ['original', '所选设备仍在当前列表中，如需退出请重新确认。'],
])('should require fresh confirmation after an uncertain logout with the %s device registration', async (revision, status) => {
  const scope = { appId: '901', userId: '41', deviceRef: 'account-device' };
  const expiresAt = '2099-01-01T12:00:00.000Z';
  const current = { deviceKeyRef: 'key-current', isCurrent: true, revision: 'current' };
  const other = { deviceKeyRef: 'key-browser-01', isCurrent: false, revision: 'original', platform: 'web' };
  const observed = { ...other, revision };
  const list = vi.fn().mockResolvedValueOnce([current, other]).mockResolvedValueOnce([current, observed]).mockResolvedValue([current]);
  const logout = vi.fn().mockRejectedValueOnce(new Error('logout result unknown')).mockResolvedValue(undefined);
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  Object.defineProperty(HTMLDialogElement.prototype, 'close', { configurable: true, value: function (this: HTMLDialogElement) { this.removeAttribute('open'); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).close;
  });
  render(<PrivateChatWorkspace scope={scope} port={messaging()} readCurrentDevice={async () => ({ expiresAt })}
    deviceManagement={{ list, logout }} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: '账号与设备' }));
  const dialog = within(screen.getByRole('dialog', { name: '账号与设备' }));
  fireEvent.click(await dialog.findByRole('button', { name: /退出 浏览器/ }));
  expect(logout).not.toHaveBeenCalled();
  fireEvent.click(dialog.getByRole('button', { name: '确认退出设备' }));
  await dialog.findByText(status);
  expect(logout).toHaveBeenNthCalledWith(1, other);
  expect(dialog.queryByRole('button', { name: '确认退出设备' })).toBeNull();
  fireEvent.click(await dialog.findByRole('button', { name: /退出 浏览器/ }));
  fireEvent.click(dialog.getByRole('button', { name: '确认退出设备' }));
  await dialog.findByText('没有其他设备');
  expect(logout).toHaveBeenNthCalledWith(2, observed);
  expect(dialog.getByText('授权有效')).toBeVisible();
});

it.each(['available', 'withdrawn'] as const)('should open a background notification in its verified conversation when the message is %s', async (state) => {
  // given
  const scope = { appId: '901', userId: '41', deviceRef: 'notice-device' };
  let incoming: ((message: IncomingMessageNotice) => void) | undefined;
  let visibility: DocumentVisibilityState = 'visible';
  const shown: TestNotification[] = [];
  class TestNotification extends EventTarget {
    static permission: NotificationPermission = 'default';
    static requestPermission = vi.fn(async () => TestNotification.permission = 'granted');
    close = vi.fn();
    constructor(readonly title: string) { super(); shown.push(this); }
  }
  vi.stubGlobal('Notification', TestNotification);
  vi.stubGlobal('isSecureContext', true);
  const focus = vi.spyOn(window, 'focus').mockImplementation(() => {});
  const visible = vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility);
  onTestFinished(() => {
    focus.mockRestore(); visible.mockRestore(); vi.unstubAllGlobals();
    for (const key of Object.keys(localStorage)) if (key.includes(scope.deviceRef)) localStorage.removeItem(key);
  });
  const sdk = { ...messaging(), subscribeIncoming: vi.fn((listener: (message: IncomingMessageNotice) => void) => {
    incoming = listener; return () => {};
  }) };
  const sequence = '9007199254740994';
  const match = { authorId: '42', randomId: '17', sequence, text: '被通知的历史消息', outgoing: false, timestampMs: 1000 };
  const latest = { ...match, randomId: '18', sequence: '9007199254741144', text: '最新消息' };
  const historyMatch = state === 'withdrawn' ? { ...match, text: '', retracted: true } : match;
  vi.mocked(sdk.getHistory).mockImplementation(async (_conversation, query) => ({
    messages: query.around ? [historyMatch] : [latest], topSequence: latest.sequence,
  }));
  render(<PrivateChatWorkspace scope={scope} port={sdk} onLogout={async () => {}} />);
  const button = await screen.findByRole('button', { name: '开启消息通知' });
  expect(TestNotification.requestPermission).not.toHaveBeenCalled();

  // when
  fireEvent.click(button);
  await screen.findByRole('button', { name: '关闭消息通知' });
  const message = { kind: 'private' as const, id: '42', appId: '901', authorId: '42', sequence: '9007199254740993', sentAt: Date.now() };
  act(() => incoming?.(message));
  expect(shown).toHaveLength(0);
  visibility = 'hidden';
  act(() => incoming?.({ ...message, sequence }));

  // then
  expect(TestNotification.requestPermission).toHaveBeenCalledTimes(1);
  expect(shown.map(({ title }) => title)).toEqual(['你有一条新消息']);
  expect(sdk.getHistory).not.toHaveBeenCalled();
  act(() => shown[0].dispatchEvent(new Event('click', { cancelable: true })));
  expect(focus).toHaveBeenCalledOnce();
  const timeline = within(screen.getByRole('log', { name: '聊天记录' }));
  if (state === 'available') {
    const target = await timeline.findByText(match.text);
    await waitFor(() => expect(target.closest('article')).toHaveFocus());
    expect(sdk.getHistory).toHaveBeenCalledExactlyOnceWith('dm:41:42', { around: sequence, limit: 50 });
    expect(sdk.markRead).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '返回最新' }));
  } else {
    await waitFor(() => expect(sdk.getHistory).toHaveBeenNthCalledWith(1, 'dm:41:42', { around: sequence, limit: 50 }));
    expect(screen.queryByRole('button', { name: '返回最新' })).toBeNull();
  }
  expect(await timeline.findByText(latest.text)).toBeVisible();
  expect(sdk.getHistory).toHaveBeenNthCalledWith(2, 'dm:41:42', { limit: 50 });
  expect(shown[0].close).toHaveBeenCalledOnce();
});

it('should show the verified current group roster and close it when membership is revoked', async () => {
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => { delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal; });
  const groupId = '9007199254741099';
  const owner = '9007199254741993';
  let notify: ((event?: GroupInvalidation) => void) | undefined;
  const sdk = { ...messaging(), verifyGroup: vi.fn(async () => ({ groupId, title: '研发群' })),
    getGroupRoster: vi.fn(async () => ({ groupId, title: '研发群', about: '群说明', memberRevision: '9007199254741994',
      selfRole: 'member' as const, canInvite: false, canRemove: false,
      members: [{ userId: owner, role: 'creator' as const }, { userId: '41', role: 'member' as const }] })) };
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ groupId, topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  vi.mocked(sdk.verifyPeer).mockImplementation(async (userId) => ({ userId, displayName: userId === owner ? '群主甲' : '我' }));
  vi.mocked(sdk.subscribeChanges).mockImplementation((listener) => { notify = listener; return () => {}; });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'roster-device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /研发群/ }));

  fireEvent.click(screen.getByRole('button', { name: '群成员' }));

  const dialog = within(screen.getByRole('dialog', { name: '群成员' }));
  expect(await dialog.findByText('群主甲')).toBeVisible();
  expect(dialog.getByText('群说明')).toBeVisible();
  expect(sdk.getGroupRoster).toHaveBeenCalledExactlyOnceWith(groupId);
  expect(dialog.queryByRole('button', { name: /邀请|移除|设为管理员/ })).toBeNull();
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [], nextOffset: null });
  await act(async () => notify?.({ groupId }));
  await waitFor(() => expect(screen.queryByRole('dialog', { name: '群成员' })).toBeNull());
  expect(screen.queryByRole('button', { name: /研发群/ })).toBeNull();
});

it('should edit the confirmed group title and description independently from the member panel', async () => {
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => { delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal; });
  const groupId = '9007199254741099';
  let title = '原群名称';
  let about = '原简介';
  let revision = 8;
  const editGroupInfo = vi.fn(async (_id: string, field: 'title' | 'about', value: string) => {
    if (field === 'title') title = value;
    else about = value;
    revision += 1;
  });
  const sdk = { ...messaging(), editGroupInfo, verifyGroup: vi.fn(async () => ({ groupId, title })),
    getGroupRoster: vi.fn(async () => ({ groupId, title, about, memberRevision: '3', infoRevision: String(revision),
      selfRole: 'creator' as const, canInvite: true, canRemove: true, canEditInfo: true,
      members: [{ userId: '41', role: 'creator' as const }] })) };
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ groupId, topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'group-info-device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /原群名称/ }));
  fireEvent.click(screen.getByRole('button', { name: '群成员' }));
  const panel = within(screen.getByRole('dialog', { name: '群成员' }));
  fireEvent.click(await panel.findByRole('button', { name: '编辑群名称' }));
  fireEvent.change(panel.getByRole('textbox', { name: '群名称' }), { target: { value: ' 新群名称 ' } });
  fireEvent.click(panel.getByRole('button', { name: '保存群名称' }));
  await panel.findByText('新群名称 · 1 人');
  expect(await screen.findByRole('heading', { name: '新群名称' })).toBeVisible();
  expect(panel.getByText('原简介')).toBeVisible();
  fireEvent.click(panel.getByRole('button', { name: '编辑群简介' }));
  fireEvent.change(panel.getByRole('textbox', { name: '群简介' }), { target: { value: '新的群简介' } });
  fireEvent.click(panel.getByRole('button', { name: '保存群简介' }));
  await panel.findByText('新的群简介');
  expect(editGroupInfo.mock.calls).toEqual([[groupId, 'title', '新群名称'], [groupId, 'about', '新的群简介']]);
});

it('should retry the exact group promotion and wait for the authoritative roster revision', async () => {
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    for (const key of Object.keys(localStorage)) if (key.includes('role-test-device')) localStorage.removeItem(key);
  });
  const groupId = '9007199254741099';
  const member = '9007199254741993';
  const operation = '018f9bea-39c8-7c3a-b27a-e11388c4db65';
  let advanced = false;
  const changeGroupMembership = vi.fn().mockRejectedValueOnce(new Error('confirmation lost'))
    .mockResolvedValue({ groupId, memberRevision: '9007199254741995', changed: true });
  const sdk = { ...messaging(), verifyGroup: vi.fn(async () => ({ groupId, title: '研发群' })), changeGroupMembership,
    getGroupRoster: vi.fn(async () => ({ groupId, title: '研发群', about: '', selfRole: 'creator' as const, canInvite: true, canRemove: true,
      memberRevision: advanced ? '9007199254741995' : '9007199254741994',
      members: [{ userId: '41', role: 'creator' as const }, { userId: member, role: advanced ? 'admin' as const : 'member' as const }] })) };
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ groupId, topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  vi.mocked(sdk.verifyPeer).mockImplementation(async (userId) => ({ userId, displayName: userId === member ? '成员甲' : '我' }));
  vi.mocked(sdk.createClientMessageId).mockReturnValue(operation);
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'role-test-device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /研发群/ }));
  fireEvent.click(screen.getByRole('button', { name: '群成员' }));
  const dialog = within(screen.getByRole('dialog', { name: '群成员' }));
  await dialog.findByText('成员甲');
  fireEvent.click(dialog.getByRole('button', { name: '设为管理员 成员甲' }));
  expect(changeGroupMembership).not.toHaveBeenCalled();
  fireEvent.click(dialog.getByRole('button', { name: '确认操作' }));
  expect(await dialog.findByRole('alert')).toHaveTextContent('群成员操作尚未确认');
  fireEvent.click(dialog.getByRole('button', { name: '重试原操作' }));
  await dialog.findByText('正在核对服务端群成员名单。');
  expect(changeGroupMembership).toHaveBeenNthCalledWith(1, operation, groupId, member, 'promote');
  expect(changeGroupMembership).toHaveBeenNthCalledWith(2, operation, groupId, member, 'promote');
  expect(dialog.queryByRole('button', { name: '取消管理员 成员甲' })).toBeNull();
  advanced = true;
  fireEvent.click(dialog.getByRole('button', { name: '刷新名单' }));
  expect(await dialog.findByRole('button', { name: '取消管理员 成员甲' })).toBeVisible();
  expect(changeGroupMembership).toHaveBeenCalledTimes(2);
});

it('should create a group by public username and reuse the operation after missing confirmation', async () => {
  const scope = { appId: '901', userId: '9007199254740993', deviceRef: 'device' };
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    localStorage.removeItem(groupCreationKey(scope));
  });
  const userId = '9007199254740994';
  const groupId = '9007199254741099';
  const createGroup = vi.fn().mockRejectedValueOnce(new Error('confirmation unavailable')).mockResolvedValue(groupId);
  const verifyGroup = vi.fn(async () => ({ groupId, title: '项目组' }));
  const sdk = { ...messaging(), createGroup, verifyGroup };
  vi.mocked(sdk.searchUsers).mockResolvedValue([{ userId, displayName: '周同事', username: 'a000000000000012' }]);
  vi.mocked(sdk.verifyPeer).mockImplementation(async (id) => ({ userId: id, displayName: '周同事', username: 'a000000000000012' }));
  vi.mocked(sdk.createClientMessageId).mockReturnValue('018f9bea-39c8-7c3a-b27a-e11388c4db65');
  const mount = () => render(<PrivateChatWorkspace scope={scope} port={sdk} onLogout={async () => {}} />);
  const workspace = mount();

  fireEvent.click(screen.getByRole('button', { name: '新建群聊' }));
  let dialog = within(screen.getByRole('dialog', { name: '新建群聊' }));
  fireEvent.change(dialog.getByLabelText('群名称'), { target: { value: ' 项目组 ' } });
  fireEvent.change(dialog.getByRole('searchbox', { name: '搜索群成员' }), { target: { value: 'a000000000000012' } });
  fireEvent.click(dialog.getByRole('button', { name: '搜索' }));
  fireEvent.click(await dialog.findByRole('button', { name: '添加 周同事' }));
  await dialog.findByRole('button', { name: '移除 周同事' });
  fireEvent.click(dialog.getByRole('button', { name: '创建群聊' }));
  expect(await dialog.findByRole('alert')).toHaveTextContent('暂未确认群聊是否已创建');
  const [operation] = createGroup.mock.calls[0];
  expect(createGroup).toHaveBeenCalledExactlyOnceWith(operation, '项目组', [userId]);
  expect(verifyGroup).not.toHaveBeenCalled();
  workspace.unmount();

  mount();
  fireEvent.click(screen.getByRole('button', { name: '继续创建群聊' }));
  dialog = within(screen.getByRole('dialog', { name: '新建群聊' }));
  fireEvent.click(dialog.getByRole('button', { name: '重试创建' }));
  await waitFor(() => expect(createGroup).toHaveBeenNthCalledWith(2, operation, '项目组', [userId]));
  expect(verifyGroup).toHaveBeenCalledExactlyOnceWith(groupId);
  await waitFor(() => expect(sdk.getHistory).toHaveBeenCalledWith(`chat:${groupId}`, { limit: 50 }));
  await waitFor(() => expect(screen.queryByRole('dialog', { name: '新建群聊' })).toBeNull());
  expect(screen.getByRole('button', { name: '新建群聊' })).toBeVisible();
});

it('should retain a refused replay across reload and allow the user to clear its checkpoint', async () => {
  const scope = { appId: '901', userId: '41', deviceRef: 'refusal-device' };
  const operation = { id: '018f9bea-39c8-7c3a-b27a-e11388c4db65', title: '旧群请求', memberIds: ['42'] };
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    localStorage.removeItem(groupCreationKey(scope));
  });
  saveGroupCreation(scope, operation);
  const createGroup = vi.fn(async () => { throw Object.assign(new Error('group no longer visible'), { code: 404 }); });
  const sdk = { ...messaging(), createGroup, verifyGroup: vi.fn() };
  const mount = () => render(<PrivateChatWorkspace scope={scope} port={sdk} onLogout={async () => {}} />);
  const initial = mount();
  fireEvent.click(screen.getByRole('button', { name: '继续创建群聊' }));
  let dialog = within(screen.getByRole('dialog', { name: '新建群聊' }));
  fireEvent.click(dialog.getByRole('button', { name: '重试创建' }));
  expect(await dialog.findByRole('alert')).toHaveTextContent('网关拒绝继续处理原请求');
  initial.unmount();

  mount();
  fireEvent.click(screen.getByRole('button', { name: '继续创建群聊' }));
  dialog = within(screen.getByRole('dialog', { name: '新建群聊' }));
  expect(dialog.queryByRole('button', { name: '重试创建' })).toBeNull();
  fireEvent.click(dialog.getByRole('button', { name: '清除本地记录' }));
  expect(localStorage.getItem(groupCreationKey(scope))).toBeNull();
  const create = dialog.getByRole('button', { name: '创建群聊' });
  expect(create).toHaveAttribute('aria-disabled', 'true');
  fireEvent.click(create);
  expect(createGroup).toHaveBeenCalledExactlyOnceWith(operation.id, operation.title, operation.memberIds);
  expect(sdk.verifyGroup).not.toHaveBeenCalled();
});

it('should reopen a confirmed group without issuing another creation after a failed membership read', async () => {
  const scope = { appId: '901', userId: '41', deviceRef: 'confirmed-device' };
  const groupId = '9007199254741099';
  const checkpoint = { id: '018f9bea-39c8-7c3a-b27a-e11388c4db65', title: '项目群', memberIds: ['42'], groupId };
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    localStorage.removeItem(groupCreationKey(scope));
  });
  const verifyGroup = vi.fn().mockRejectedValueOnce(new Error('group detail read failed')).mockResolvedValue({ groupId, title: checkpoint.title });
  const createGroup = vi.fn();
  const sdk = { ...messaging(), createGroup, verifyGroup };
  saveGroupCreation(scope, checkpoint);
  render(<PrivateChatWorkspace scope={scope} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(screen.getByRole('button', { name: '继续创建群聊' }));
  const dialog = within(screen.getByRole('dialog', { name: '新建群聊' }));

  fireEvent.click(dialog.getByRole('button', { name: '打开群聊' }));
  expect(await dialog.findByRole('alert')).toHaveTextContent('群聊已创建，当前无法打开');
  expect(sdk.getHistory).not.toHaveBeenCalled();
  expect(localStorage.getItem(groupCreationKey(scope))).toBe(JSON.stringify(checkpoint));
  fireEvent.click(dialog.getByRole('button', { name: '打开群聊' }));
  await waitFor(() => expect(sdk.getHistory).toHaveBeenCalledExactlyOnceWith(`chat:${groupId}`, { limit: 50 }));
  await waitFor(() => expect(localStorage.getItem(groupCreationKey(scope))).toBeNull());
  expect(createGroup).not.toHaveBeenCalled();
});

it('should react to an incoming message by its exact key and update the chip from history', async () => {
  const message: PrivateMessage = { authorId: '42', randomId: '-9007199254740995', sequence: '9007199254740993',
    text: '收到的消息正文', outgoing: false, timestampMs: 1_000 };
  let history = { messages: [message], topSequence: message.sequence };
  let notify: (() => void) | undefined;
  const queueReaction = vi.fn(async () => {});
  const sdk = { ...messaging(), queueReaction };
  vi.mocked(sdk.createClientMessageId).mockReturnValueOnce('test-message').mockReturnValueOnce('remove-reaction');
  vi.mocked(sdk.getHistory).mockImplementation(async () => history);
  vi.mocked(sdk.subscribeChanges).mockImplementation((listener) => { notify = listener; return () => {}; });
  vi.mocked(sdk.getDeliveryState).mockImplementation(async (id) => ({ state: 'sent',
    convSeq: id === 'remove-reaction' ? '9007199254740995' : '9007199254740994', randomId: '71', pts: '85' }));
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const row = within(await screen.findByRole('article', { name: '收到的消息' }));

  fireEvent.click(row.getByRole('button', { name: '回应这条消息' }));
  fireEvent.click(row.getByRole('button', { name: '添加回应 👍' }));

  await waitFor(() => expect(queueReaction).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'test-message',
    { authorId: message.authorId, randomId: message.randomId, sequence: message.sequence }, '👍', false));
  expect(row.queryByRole('button', { name: '移除回应 👍，1 人' })).toBeNull();
  const confirmed: PrivateMessage = { ...message, reactionAsOf: '9007199254740994', reactions: [{ emoji: '👍', count: 1, chosen: true }] };
  history = { ...history, messages: [confirmed] };
  await act(async () => notify?.());
  const selected = await row.findByRole('button', { name: '移除回应 👍，1 人' });
  expect(selected).toHaveAttribute('aria-pressed', 'true');
  await waitFor(() => expect(selected).toBeEnabled());
  fireEvent.click(selected);
  await waitFor(() => expect(queueReaction).toHaveBeenNthCalledWith(2, 'dm:41:42', 'remove-reaction',
    { authorId: message.authorId, randomId: message.randomId, sequence: message.sequence }, '👍', true));
  expect(selected).toBeVisible();
  history = { ...history, messages: [{ ...message, reactionAsOf: '9007199254740995', reactions: [] }] };
  await act(async () => notify?.());
  await waitFor(() => expect(row.queryByRole('button', { name: '移除回应 👍，1 人' })).toBeNull());
  expect(row.getByText(message.text)).toBeVisible();
});

it('should confirm the exact authored withdrawal and wait for authoritative readback', async () => {
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  Object.defineProperty(HTMLDialogElement.prototype, 'close', { configurable: true, value: function (this: HTMLDialogElement) { this.removeAttribute('open'); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).close;
  });
  const own: PrivateMessage = { authorId: '41', randomId: '-9007199254740995', sequence: '9007199254740993',
    text: '我发送的文件说明', outgoing: true, timestampMs: 1_000,
    attachment: { kind: 'file', fileId: 'fixture', fileName: '原文件.bin', mimeType: 'application/octet-stream', sizeBytes: '5' } };
  const incoming = { authorId: '42', randomId: '14', sequence: '9007199254740994',
    text: '对方发的正文', outgoing: false, timestampMs: 2_000 };
  let server = own;
  let sent = false;
  const queueRetraction = vi.fn(async () => {});
  const sdk = { ...messaging(), queueRetraction };
  vi.mocked(sdk.getHistory).mockImplementation(async () => ({ messages: [server, incoming], topSequence: incoming.sequence }));
  vi.mocked(sdk.getDeliveryState).mockImplementation(async () => sent
    ? { state: 'sent', convSeq: '9007199254740995', randomId: '11', pts: '92' } : { state: 'queued' });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const timeline = within(screen.getByRole('log', { name: '聊天记录' }));
  const row = within(await timeline.findByRole('article', { name: '我发送的消息' }));
  const other = within(await timeline.findByRole('article', { name: '收到的消息' }));
  expect(other.queryByRole('button', { name: '撤回这条消息' })).toBeNull();
  const draft = screen.getByLabelText('消息', { exact: true });
  fireEvent.change(draft, { target: { value: '保留未发送草稿' } });
  fireEvent.click(row.getByRole('button', { name: '撤回这条消息' }));
  let dialog = within(screen.getByRole('dialog', { name: '撤回消息' }));
  fireEvent.click(dialog.getByRole('button', { name: '取消' }));
  expect(queueRetraction).not.toHaveBeenCalled();
  fireEvent.click(row.getByRole('button', { name: '撤回这条消息' }));
  dialog = within(screen.getByRole('dialog', { name: '撤回消息' }));
  fireEvent.click(dialog.getByRole('button', { name: '确认撤回' }));
  await waitFor(() => expect(queueRetraction).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'test-message',
    { authorId: own.authorId, randomId: own.randomId, sequence: own.sequence }));
  expect(await row.findByText('等待撤回确认')).toBeVisible();
  expect(row.getByText(own.text)).toBeVisible();
  expect(draft).toHaveValue('保留未发送草稿');
  sent = true;
  expect(await row.findByText('正在同步撤回状态')).toBeVisible();
  expect(row.getByText(own.text)).toBeVisible();
  server = { ...own, text: '消息已撤回', retracted: true, attachment: undefined };
  expect(await row.findByText('消息已撤回')).toBeVisible();
  expect(row.queryByText(own.text)).toBeNull();
  expect(row.queryByRole('button')).toBeNull();
  expect(sdk.queueText).not.toHaveBeenCalled();
});

it('should close a stale editor and drop the withdrawn reply while retaining the composed draft', async () => {
  const initial: PrivateMessage = { authorId: '41', randomId: '73', sequence: '9007199254740993',
    text: '被另一台设备撤回的原文', outgoing: true, timestampMs: 1_000, editable: true };
  let server = initial;
  let notify: (() => void) | undefined;
  const sdk = { ...messaging(), queueTextEdit: vi.fn(async () => {}), queueTextReply: vi.fn(async () => {}) };
  vi.mocked(sdk.getHistory).mockImplementation(async () => ({ messages: [server], topSequence: initial.sequence }));
  vi.mocked(sdk.subscribeChanges).mockImplementation((listener) => { notify = listener; return () => {}; });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const timeline = within(screen.getByRole('log', { name: '聊天记录' }));
  const row = within(await timeline.findByRole('article', { name: '我发送的消息' }));
  fireEvent.click(row.getByRole('button', { name: '回复这条消息' }));
  fireEvent.change(screen.getByLabelText('消息', { exact: true }), { target: { value: '仍要发送的普通草稿' } });
  fireEvent.click(row.getByRole('button', { name: '编辑这条消息' }));
  expect(screen.getByRole('textbox', { name: '编辑消息正文' })).toHaveValue(initial.text);
  server = { ...initial, text: '消息已撤回', retracted: true, editable: false };
  await act(async () => notify?.());
  expect(await row.findByText('消息已撤回')).toBeVisible();
  expect(screen.queryByRole('textbox', { name: '编辑消息正文' })).toBeNull();
  expect(screen.queryByRole('group', { name: '正在回复' })).toBeNull();
  expect(screen.queryByText(initial.text)).toBeNull();
  const draft = screen.getByLabelText('消息', { exact: true });
  expect(draft).toHaveValue('仍要发送的普通草稿');
  fireEvent.keyDown(draft, { key: 'Enter' });
  await waitFor(() => expect(sdk.queueText).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'test-message', '仍要发送的普通草稿'));
  expect(sdk.queueTextReply).not.toHaveBeenCalled();
});

it('should render a withdrawn row without its old body or message actions', async () => {
  const withdrawn = { authorId: '41', randomId: '-9007199254740995', sequence: '9007199254740993',
    text: '旧消息正文', outgoing: true, timestampMs: 1_000, editable: true, retracted: true };
  const sdk = { ...messaging(), queueTextEdit: vi.fn(async () => {}), queueTextReply: vi.fn(async () => {}),
    queueForward: vi.fn(async () => {}) };
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [withdrawn], topSequence: withdrawn.sequence });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const timeline = within(screen.getByRole('log', { name: '聊天记录' }));
  const row = within(await timeline.findByRole('article', { name: '我发送的消息' }));
  expect(row.getByText('消息已撤回')).toBeVisible();
  expect(row.queryByText('旧消息正文')).toBeNull();
  expect(row.queryByRole('button')).toBeNull();
});

it('should queue the exact authored message edit and keep the independent draft until the server confirms', async () => {
  const own = { authorId: '41', randomId: '-9007199254740995', sequence: '9007199254740993',
    text: '我要修改的原文', outgoing: true, timestampMs: 1_000, editable: true };
  const incoming = { authorId: '42', randomId: '14', sequence: '9007199254740994',
    text: '别人发的正文', outgoing: false, timestampMs: 2_000, editable: false };
  let server: PrivateMessage = own;
  let sent = false;
  const sdk = { ...messaging(), queueTextEdit: vi.fn(async () => {}) };
  vi.mocked(sdk.getHistory).mockImplementation(async () => ({ messages: [server, incoming], topSequence: incoming.sequence }));
  vi.mocked(sdk.getDeliveryState).mockImplementation(async () => sent
    ? { state: 'sent', convSeq: '9007199254740995', randomId: '11', pts: '92' } : { state: 'queued' });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const timeline = within(screen.getByRole('log', { name: '聊天记录' }));
  const row = within((await timeline.findByText(own.text)).closest('article')!);
  const other = within((await timeline.findByText(incoming.text)).closest('article')!);
  expect(other.queryByRole('button', { name: '编辑这条消息' })).toBeNull();
  fireEvent.change(screen.getByLabelText('消息', { exact: true }), { target: { value: '另一条消息的草稿' } });
  fireEvent.click(row.getByRole('button', { name: '编辑这条消息' }));
  const editor = screen.getByRole('textbox', { name: '编辑消息正文' });
  expect(editor).toHaveValue(own.text);
  expect(editor).toHaveFocus();
  fireEvent.change(editor, { target: { value: '已修订的消息原文' } });
  fireEvent.keyDown(editor, { key: 'Enter' });
  await waitFor(() => expect(sdk.queueTextEdit).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'test-message',
    { authorId: own.authorId, randomId: own.randomId, sequence: own.sequence }, '已修订的消息原文'));
  expect(await screen.findByLabelText('消息', { exact: true })).toHaveValue('另一条消息的草稿');
  expect(row.getByText(own.text)).toBeVisible();
  expect(row.getByText('等待编辑确认')).toBeVisible();
  expect(timeline.queryByText('已修订的消息原文')).toBeNull();

  server = { ...own, text: '已修订的消息原文', edited: true, editRevision: 1, editAsOf: '9007199254740995' };
  sent = true;
  expect(await row.findByText('已修订的消息原文')).toBeVisible();
  expect(row.getByText('已编辑')).toBeVisible();
  expect(row.queryByText('等待编辑确认')).toBeNull();
  expect(sdk.queueText).not.toHaveBeenCalled();
});

it('should label only committed edited messages alongside their original timestamps', async () => {
  const sdk = messaging();
  vi.mocked(sdk.getHistory).mockResolvedValue({
    topSequence: '9007199254740994',
    messages: [
      { authorId: '42', randomId: '1', sequence: '9007199254740993', outgoing: false,
        text: '已确认的新版正文', timestampMs: 1_000, edited: true },
      { authorId: '42', randomId: '2', sequence: '9007199254740994', outgoing: false,
        text: '普通消息', timestampMs: 2_000 },
    ],
  });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const timeline = within(screen.getByRole('log', { name: '聊天记录' }));
  const edited = (await timeline.findByText('已确认的新版正文')).closest('article')!;
  const original = (await timeline.findByText('普通消息')).closest('article')!;
  expect(within(edited).getByText('已编辑')).toBeVisible();
  expect(edited.querySelector('time')).toHaveAttribute('datetime', new Date(1_000).toISOString());
  expect(within(original).queryByText('已编辑')).toBeNull();
});

it('should forward the exact source message into the chosen dialog without moving the active draft', async () => {
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  Object.defineProperty(HTMLDialogElement.prototype, 'close', { configurable: true, value: function (this: HTMLDialogElement) { this.removeAttribute('open'); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).close;
  });
  const source = { authorId: '42', randomId: '-9007199254740993', sequence: '9007199254740995',
    text: '要转发的内容', outgoing: false, timestampMs: 1000 };
  const queueForward = vi.fn(async () => {});
  const sdk = { ...messaging(), queueForward };
  vi.mocked(sdk.getHistory).mockImplementation(async (conversation) => conversation === 'dm:41:42'
    ? { messages: [source], topSequence: source.sequence } : { messages: [], topSequence: '0' });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const draft = screen.getByLabelText('消息', { exact: true });
  fireEvent.change(draft, { target: { value: '原会话的草稿' } });
  fireEvent.click(await screen.findByRole('button', { name: '转发这条消息' }));
  const dialog = screen.getByRole('dialog', { name: '转发消息' });
  fireEvent.click(within(dialog).getByRole('button', { name: '转发到 Carol' }));
  await waitFor(() => expect(queueForward).toHaveBeenCalledExactlyOnceWith('dm:41:43', 'test-message', {
    conversation: 'dm:41:42', authorId: '42', randomId: source.randomId, sequence: source.sequence,
  }, { dropAuthor: false, dropCaption: false }));
  expect(screen.getByRole('heading', { name: 'Bob' })).toBeVisible();
  expect(draft).toHaveValue('原会话的草稿');
});

it('should display a confirmed manual unread mark without changing the unread count or sending a read receipt', async () => {
  let unreadMark = false;
  let complete!: () => void;
  const setDialogUnread = vi.fn((_conversation: string, unread: boolean) => new Promise<void>((resolve) => {
    complete = () => { unreadMark = unread; resolve(); };
  }));
  const sdk = { ...messaging(), setDialogUnread };
  vi.mocked(sdk.getDialogs).mockImplementation(async () => ({
    dialogs: [{ peerId: '42', topSequence: '7', readInbox: '7', readOutbox: '0', unread: 0, unreadMark }], nextOffset: null,
  }));
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  const list = screen.getByRole('navigation', { name: '会话列表' });
  fireEvent.click(await within(list).findByRole('button', { name: /Bob/ }));
  fireEvent.click(screen.getByRole('button', { name: '标为未读' }));
  expect(setDialogUnread).toHaveBeenCalledExactlyOnceWith('dm:41:42', true);
  expect(within(list).queryByLabelText('已标为未读')).toBeNull();
  await act(async () => complete());
  expect(await within(list).findByLabelText('已标为未读')).toBeVisible();
  expect(sdk.markRead).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('button', { name: '取消未读标记' }));
  expect(setDialogUnread).toHaveBeenLastCalledWith('dm:41:42', false);
  await act(async () => complete());
  expect(within(list).queryByLabelText('已标为未读')).toBeNull();
});

it('should jump from scoped search to an older full-width sequence and return to the latest messages', async () => {
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  Object.defineProperty(HTMLDialogElement.prototype, 'close', { configurable: true, value: function (this: HTMLDialogElement) { this.removeAttribute('open'); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).close;
  });
  const sequence = '9007199254740993';
  const match = { authorId: '42', randomId: '17', sequence, text: '较早的关键词', outgoing: false, timestampMs: 1000 };
  const latest = { ...match, randomId: '18', sequence: '9007199254741099', text: '最新消息' };
  const searchMessages = vi.fn(async () => ({ messages: [match], nextBefore: null }));
  const sdk = { ...messaging(), searchMessages };
  vi.mocked(sdk.getHistory).mockImplementation(async (_conversation, query) => ({
    messages: 'around' in query ? [match] : [latest], topSequence: latest.sequence,
  }));
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk}
    onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const timeline = screen.getByRole('log', { name: '聊天记录' });
  await within(timeline).findByText('最新消息');
  fireEvent.click(screen.getByRole('button', { name: '搜索消息' }));
  fireEvent.change(screen.getByRole('searchbox', { name: '搜索此会话' }), { target: { value: '关键词' } });
  fireEvent.click(screen.getByRole('button', { name: '搜索' }));
  fireEvent.click(await screen.findByRole('button', { name: /较早的关键词/ }));
  expect(searchMessages).toHaveBeenCalledExactlyOnceWith('dm:41:42', '关键词', undefined);
  expect(sdk.getHistory).toHaveBeenCalledWith('dm:41:42', { around: sequence, limit: 50 });
  await waitFor(() => expect(within(timeline).getByText('较早的关键词').closest('article')).toHaveFocus());
  fireEvent.click(screen.getByRole('button', { name: '返回最新' }));
  expect(await within(timeline).findByText('最新消息')).toBeVisible();
});

it.each(['retracted', 'missing'] as const)('should remove a %s search match and keep searching in the same conversation', async (state) => {
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  Object.defineProperty(HTMLDialogElement.prototype, 'close', { configurable: true, value: function (this: HTMLDialogElement) { this.removeAttribute('open'); } });
  onTestFinished(() => {
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal;
    delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).close;
  });
  const expired = { authorId: '42', randomId: '18', sequence: '9007199254740994', text: '过期关键词', outgoing: false, timestampMs: 1001 };
  const match = { ...expired, randomId: '17', sequence: '9007199254740993', text: '有效关键词' };
  const latest = { ...expired, randomId: '19', sequence: '9007199254741099', text: '最新消息' };
  const searchMessages = vi.fn<NonNullable<PrivateMessagingPort['searchMessages']>>(async (_conversation, _query, before) => before
    ? { messages: [match], nextBefore: null }
    : { messages: [expired], nextBefore: expired.sequence });
  const sdk = { ...messaging(), searchMessages };
  const expiredHistory = state === 'retracted' ? [{ ...expired, text: '', retracted: true }] : [];
  const messagesByAnchor = new Map([[match.sequence, [match]], [expired.sequence, expiredHistory]]);
  vi.mocked(sdk.getHistory).mockImplementation(async (_conversation, query) => ({
    messages: query.around ? messagesByAnchor.get(query.around) ?? [] : [latest], topSequence: latest.sequence,
  }));
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk}
    onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const timeline = screen.getByRole('log', { name: '聊天记录' });
  await within(timeline).findByText('最新消息');
  const draft = screen.getByRole('textbox', { name: /^消息$/ });
  fireEvent.change(draft, { target: { value: '保留草稿' } });
  vi.mocked(sdk.markRead).mockClear();
  fireEvent.click(screen.getByRole('button', { name: '搜索消息' }));
  const dialog = within(screen.getByRole('dialog', { name: '搜索消息' }));
  const searchbox = dialog.getByRole('searchbox', { name: '搜索此会话' });
  fireEvent.change(searchbox, { target: { value: '关键词' } });
  fireEvent.click(dialog.getByRole('button', { name: '搜索' }));
  fireEvent.click(await dialog.findByRole('button', { name: /过期关键词/ }));
  expect(await dialog.findByText('这条消息已不可用。')).toHaveAttribute('role', 'alert');
  expect(dialog.queryByText('过期关键词')).toBeNull();
  expect(searchbox).toHaveFocus();
  expect(within(timeline).getByText('最新消息')).toBeVisible();
  fireEvent.click(dialog.getByRole('button', { name: '继续查找' }));
  expect(searchMessages).toHaveBeenLastCalledWith('dm:41:42', '关键词', expired.sequence);
  fireEvent.click(await dialog.findByRole('button', { name: /有效关键词/ }));
  await waitFor(() => expect(within(timeline).getByText('有效关键词').closest('article')).toHaveFocus());
  expect(draft).toHaveValue('保留草稿');
  expect(sdk.markRead).not.toHaveBeenCalled();
});

it('should wait for Chinese composition and then navigate message search results by keyboard', async () => {
  enableCallDialog();
  const hit = { authorId: '42', randomId: '17', sequence: '9007199254740993', text: '关键词消息', outgoing: false, timestampMs: 1000 };
  const searchMessages = vi.fn(async () => ({ messages: [hit], nextBefore: null }));
  const sdk = { ...messaging(), searchMessages };
  vi.mocked(sdk.getHistory).mockImplementation(async (_conversation, query) => ({
    messages: query.around ? [hit] : [], topSequence: hit.sequence,
  }));
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk}
    onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const draft = screen.getByRole('textbox', { name: /^消息$/ });
  fireEvent.change(draft, { target: { value: '保留草稿' } });
  fireEvent.click(screen.getByRole('button', { name: '搜索消息' }));
  const dialog = within(screen.getByRole('dialog', { name: '搜索消息' }));
  const input = dialog.getByRole('searchbox', { name: '搜索此会话' });
  const form = dialog.getByRole('search');

  fireEvent.compositionStart(input);
  fireEvent.change(input, { target: { value: '关键' } });
  fireEvent.submit(form);
  expect(searchMessages).not.toHaveBeenCalled();
  fireEvent.compositionEnd(input);
  fireEvent.change(input, { target: { value: '关键词' } });
  expect(fireEvent.keyDown(input, { key: 'Enter', keyCode: 229 })).toBe(false);
  fireEvent.submit(form);
  const result = await dialog.findByRole('button', { name: /关键词消息/ });
  fireEvent.keyDown(input, { key: 'ArrowDown' });
  expect(result).toHaveFocus();
  fireEvent.keyDown(result, { key: 'ArrowUp' });
  expect(input).toHaveFocus();
  fireEvent.click(result);

  const timeline = within(screen.getByRole('log', { name: '聊天记录' }));
  await waitFor(() => expect(timeline.getByText(hit.text).closest('article')).toHaveFocus());
  expect(searchMessages).toHaveBeenCalledExactlyOnceWith('dm:41:42', '关键词', undefined);
  expect(draft).toHaveValue('保留草稿');
});

it('should explain when the installed messaging runtime cannot search a conversation', async () => {
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={messaging()}
    onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const search = screen.getByRole('button', { name: '搜索消息（当前版本暂不可用）' });
  expect(search).toBeDisabled();
  expect(search).toHaveAttribute('title', '当前消息组件版本暂不支持会话内搜索');
});

it('should move a private conversation only after its confirmed pin changes', async () => {
  let rank: number | undefined;
  let complete!: () => void;
  const setDialogPinned = vi.fn((_conversation: string, pinned: boolean) => new Promise<void>((resolve) => {
    complete = () => { rank = pinned ? 8 : undefined; resolve(); };
  }));
  const sdk = { ...messaging(), setDialogPinned };
  vi.mocked(sdk.getDialogs).mockImplementation(async () => ({
    dialogs: ['42', '43'].map((peerId) => ({ peerId, topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0,
      ...(rank && peerId === '43' ? { pinRank: rank } : {}) })),
    nextOffset: null,
  }));
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk}
    onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Carol/ }));
  const list = screen.getByRole('navigation', { name: '会话列表' });
  const pin = screen.getByRole('button', { name: '置顶会话' });
  fireEvent.click(pin);
  expect(pin).toBeDisabled();
  expect(setDialogPinned).toHaveBeenCalledExactlyOnceWith('dm:41:43', true);
  expect(within(list).getAllByRole('button')[0]).toHaveTextContent('Bob');
  expect(within(list).queryByLabelText('已置顶')).toBeNull();
  await act(async () => complete());
  expect(within(list).getAllByRole('button')[0]).toHaveTextContent('Carol');
  expect(within(list).getByLabelText('已置顶')).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: '取消置顶' }));
  expect(setDialogPinned).toHaveBeenLastCalledWith('dm:41:43', false);
  await act(async () => complete());
  expect(within(list).getAllByRole('button')[0]).toHaveTextContent('Bob');
  expect(within(list).queryByLabelText('已置顶')).toBeNull();
  expect(screen.getByRole('heading', { name: 'Carol' })).toBeVisible();
});

it('should rank a group pin with private conversations and remove the group after losing membership', async () => {
  const groupId = '9007199254741099';
  const positions = { topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 };
  let rank = 0;
  let member = true;
  let complete!: () => void;
  const setDialogPinned = vi.fn((_conversation: string, pinned: boolean) => new Promise<void>((resolve) => {
    complete = () => { rank = pinned ? 9 : 0; resolve(); };
  }));
  const sdk = { ...messaging(), setDialogPinned,
    verifyGroup: vi.fn(async () => ({ groupId, title: '研发群' })) };
  vi.mocked(sdk.getDialogs).mockImplementation(async () => ({
    dialogs: [{ peerId: '42', ...positions, pinRank: 8 },
      ...(member ? [{ groupId, ...positions, pinRank: rank }] : [])], nextOffset: null,
  }));
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'group-pin-device' }} port={sdk}
    onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /研发群/ }));
  const list = screen.getByRole('navigation', { name: '会话列表' });
  const pin = screen.getByRole('button', { name: '置顶会话' });
  fireEvent.click(pin);
  expect(setDialogPinned).toHaveBeenCalledExactlyOnceWith(`chat:${groupId}`, true);
  expect(within(list).getAllByRole('button')[0]).toHaveTextContent('Bob');
  await act(async () => complete());
  expect(within(list).getAllByRole('button')[0]).toHaveTextContent('研发群');
  expect(within(list).getAllByLabelText('已置顶')).toHaveLength(2);
  fireEvent.click(screen.getByRole('button', { name: '取消置顶' }));
  expect(setDialogPinned).toHaveBeenLastCalledWith(`chat:${groupId}`, false);
  await act(async () => complete());
  expect(within(list).getAllByRole('button')[0]).toHaveTextContent('Bob');
  expect(within(list).getAllByLabelText('已置顶')).toHaveLength(1);
  sdk.setDialogPinned.mockRejectedValueOnce(Object.assign(new Error('group unavailable'), { code: 404 }));
  member = false;
  fireEvent.click(screen.getByRole('button', { name: '置顶会话' }));
  await waitFor(() => expect(within(list).queryByRole('button', { name: /研发群/ })).toBeNull());
});

it('should show only the open private peer typing and clear it on cancel, expiry and disconnect', async () => {
  let update: ((event: { userId: string; active: boolean }) => void) | undefined;
  let connection!: (connected: boolean) => void;
  const unsubscribe = vi.fn(() => { update = undefined; });
  const sdk = { ...messaging(), subscribeTyping: (next: typeof update) => { update = next; return unsubscribe; } };
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk}
    subscribeConnectivity={(_scope, report) => { connection = report; return () => {}; }} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const pulse = (userId: string, active: boolean) => act(() => update?.({ userId, active }));
  pulse('43', true);
  expect(screen.queryByText('正在输入…')).toBeNull();
  pulse('42', true);
  expect(screen.getByText('正在输入…')).toBeVisible();
  pulse('42', false);
  expect(screen.queryByText('正在输入…')).toBeNull();
  vi.useFakeTimers();
  onTestFinished(() => { vi.useRealTimers(); });
  pulse('42', true);
  act(() => vi.advanceTimersByTime(5_000));
  expect(screen.queryByText('正在输入…')).toBeNull();
  pulse('42', true);
  act(() => connection(false));
  expect(screen.queryByText('正在输入…')).toBeNull();
  expect(unsubscribe).toHaveBeenCalled();
});

it('should publish throttled typing for the current draft and cancel on send, expiry or conversation switch', async () => {
  const setTyping = vi.fn(async () => {});
  const sdk = { ...messaging(), setTyping };
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const carol = screen.getByRole('button', { name: /Carol/ });
  const input = screen.getByLabelText('消息', { exact: true });
  // Keep the browser's animation scheduler live when submit moves focus during this typing test.
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] });
  onTestFinished(() => { vi.useRealTimers(); });
  fireEvent.change(input, { target: { value: '  ' } });
  expect(setTyping).not.toHaveBeenCalled();
  fireEvent.change(input, { target: { value: '你' } });
  fireEvent.change(input, { target: { value: '你好' } });
  expect(setTyping.mock.calls).toEqual([['dm:41:42', true]]);
  act(() => vi.advanceTimersByTime(2_500));
  fireEvent.change(input, { target: { value: '你好！' } });
  act(() => vi.advanceTimersByTime(4_000));
  expect(setTyping.mock.calls).toEqual([['dm:41:42', true], ['dm:41:42', true], ['dm:41:42', false]]);
  fireEvent.change(input, { target: { value: '你好！！' } });
  fireEvent.click(carol);
  expect(setTyping).toHaveBeenLastCalledWith('dm:41:42', false);
  fireEvent.change(screen.getByLabelText('消息', { exact: true }), { target: { value: 'Hi Carol' } });
  expect(setTyping).toHaveBeenLastCalledWith('dm:41:43', true);
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '发送' })); });
  expect(setTyping).toHaveBeenLastCalledWith('dm:41:43', false);
});

it('should show independently expiring group typists and cancel the local draft on leaving', async () => {
  const groupId = '9007199254741099';
  const positions = { topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 };
  let update: ((event: { groupId: string; userId: string; active: boolean }) => void) | undefined;
  const sdk = { ...messaging(), setTyping: vi.fn(async () => {}),
    verifyGroup: vi.fn(async () => ({ groupId, title: '研发群' })),
    subscribeTyping: (next: typeof update) => { update = next; return () => { update = undefined; }; } };
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ peerId: '42', ...positions }, { groupId, ...positions }], nextOffset: null });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'group-typing-device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /研发群/ }));
  vi.useFakeTimers();
  onTestFinished(() => { vi.useRealTimers(); });
  const pulse = (userId: string, active: boolean, target = groupId) => act(() => update?.({ groupId: target, userId, active }));
  pulse('41', true);
  pulse('42', true, '9');
  expect(screen.queryByText(/正在输入/)).toBeNull();
  pulse('42', true);
  expect(screen.getByText('1 人正在输入…')).toBeVisible();
  act(() => vi.advanceTimersByTime(2_000));
  pulse('43', true);
  expect(screen.getByText('2 人正在输入…')).toBeVisible();
  act(() => vi.advanceTimersByTime(3_000));
  expect(screen.getByText('1 人正在输入…')).toBeVisible();
  pulse('42', false);
  expect(screen.getByText('1 人正在输入…')).toBeVisible();
  pulse('43', false);
  expect(screen.queryByText(/正在输入/)).toBeNull();
  fireEvent.change(screen.getByLabelText('消息', { exact: true }), { target: { value: '群里输入' } });
  expect(sdk.setTyping).toHaveBeenCalledExactlyOnceWith(`chat:${groupId}`, true);
  fireEvent.click(screen.getByRole('button', { name: /Bob/ }));
  expect(sdk.setTyping).toHaveBeenLastCalledWith(`chat:${groupId}`, false);
  pulse('43', true);
  expect(screen.queryByText(/正在输入/)).toBeNull();
});

it('should retry the same confirmed attachment without reuploading or switching conversations', async () => {
  const object = { fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', kind: 'file' as const };
  const upload = vi.fn(async () => object);
  const queue = vi.fn().mockRejectedValueOnce(new Error('commit outcome unknown')).mockResolvedValue(undefined);
  const sdk = { ...messaging(), attachmentUploads: { upload, queue } };
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  const bob = await screen.findByRole('button', { name: /Bob/ });
  const carol = await screen.findByRole('button', { name: /Carol/ });
  fireEvent.click(bob);
  const file = new File(['attachment bytes'], 'notes.txt', { type: 'text/plain' });
  fireEvent.change(screen.getByLabelText('上传文件'), { target: { files: [file] } });
  fireEvent.change(screen.getByRole('textbox', { name: '消息' }), { target: { value: '原始提交说明' } });
  fireEvent.click(screen.getByRole('button', { name: '发送附件' }));
  const retry = await screen.findByRole('button', { name: '重试附件' });
  expect(screen.queryByRole('button', { name: '移除附件' })).toBeNull();
  expect(screen.getByText('附件提交结果待确认')).toBeVisible();
  fireEvent.click(carol);
  await waitFor(() => expect(screen.queryByText('notes.txt')).toBeNull());
  fireEvent.click(bob);
  const draft = await screen.findByRole('textbox', { name: '消息' });
  fireEvent.change(draft, { target: { value: '后续草稿不应改写原消息' } });
  fireEvent.click(await screen.findByRole('button', { name: '重试附件' }));
  await waitFor(() => expect(queue).toHaveBeenCalledTimes(2));
  expect(retry).not.toBeInTheDocument();
  expect(upload).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'test-message', file, expect.any(AbortSignal), expect.any(Function));
  expect(queue.mock.calls).toEqual([
    ['dm:41:42', 'test-message', object, '原始提交说明'],
    ['dm:41:42', 'test-message', object, '原始提交说明'],
  ]);
  expect(draft).toHaveValue('后续草稿不应改写原消息');
});

it('should restart interrupted upload progress and use the edited caption before its first submission', async () => {
  const object = { fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', kind: 'file' as const };
  let staleProgress!: (bytes: number) => void;
  let complete!: () => void;
  const upload = vi.fn<NonNullable<PrivateMessagingPort['attachmentUploads']>['upload']>()
    .mockImplementationOnce(async (_conversation, _id, _file, _signal, progress) => {
      staleProgress = progress;
      progress(7);
      throw new Error('upload interrupted');
    })
    .mockImplementationOnce((_conversation, _id, _file, _signal, progress) => new Promise((resolve) => {
      progress(2);
      complete = () => resolve(object);
    }));
  const queue = vi.fn(async () => {});
  const sdk = { ...messaging(), attachmentUploads: { upload, queue } };
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  const bob = await screen.findByRole('button', { name: /Bob/ });
  const carol = await screen.findByRole('button', { name: /Carol/ });
  fireEvent.click(bob);
  const draft = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(draft, { target: { value: '原来的说明' } });
  const file = new File(['12345678'], 'retry.bin');
  fireEvent.change(screen.getByLabelText('上传文件'), { target: { files: [file] } });
  fireEvent.click(screen.getByRole('button', { name: '发送附件' }));
  const retry = await screen.findByRole('button', { name: '重试附件' });
  expect(screen.getByRole('button', { name: '移除附件' })).toBeVisible();
  fireEvent.change(draft, { target: { value: '改过的说明' } });
  fireEvent.click(retry);
  const progress = await screen.findByRole('progressbar', { name: 'retry.bin 上传进度' });
  expect(progress).toHaveValue(2);
  act(() => staleProgress(8));
  expect(progress).toHaveValue(2);

  fireEvent.click(carol);
  await screen.findByRole('heading', { name: 'Carol' });
  const otherDraft = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(otherDraft, { target: { value: '另一会话的草稿' } });
  expect(screen.queryByText('retry.bin')).toBeNull();
  await act(async () => complete());
  expect(queue).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'test-message', object, '改过的说明');
  expect(upload.mock.calls.map(([conversation, id]) => [conversation, id])).toEqual([['dm:41:42', 'test-message'], ['dm:41:42', 'test-message']]);
  expect(otherDraft).toHaveValue('另一会话的草稿');
});

it('should cancel a file read before queueing its message and ignore a late upload response', async () => {
  let settle!: (value: { fileId: string; kind: 'file' }) => void;
  const upload = vi.fn((_key: string, _id: string, _file: File, _signal: AbortSignal, progress: (bytes: number) => void) =>
    new Promise<{ fileId: string; kind: 'file' }>((resolve) => { settle = resolve; progress(4); }));
  const queue = vi.fn();
  const sdk = { ...messaging(), attachmentUploads: { upload, queue } };
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const file = new File(['12345678'], 'cancel.bin');
  const text = screen.getByRole('textbox', { name: '消息' });
  const item = { kind: 'file', type: '', getAsFile: () => file };
  fireEvent.paste(text, { clipboardData: { items: [item] } });
  fireEvent.click(screen.getByRole('button', { name: '发送附件' }));
  expect(await screen.findByRole('progressbar', { name: 'cancel.bin 上传进度' })).toHaveAttribute('value', '4');
  fireEvent.click(screen.getByRole('button', { name: '取消附件' }));
  expect(upload.mock.calls[0][3].aborted).toBe(true);
  await act(async () => { settle({ fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', kind: 'file' }); });
  expect(queue).not.toHaveBeenCalled();
  expect(screen.queryByText('cancel.bin')).toBeNull();
});

it('should show attachment captions, accessible file details and inert filenames in the actual conversation', async () => {
  const sdk = messaging();
  const fileName = '<img onerror=alert(1)>.html';
  const message = { authorId: '42', randomId: '7', sequence: '8', text: '正文说明', outgoing: false, timestampMs: 1000,
    attachment: { kind: 'file' as const, fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9',
      fileName, mimeType: 'text/html', sizeBytes: '1536' } };
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [message], topSequence: '8' });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const bubble = await screen.findByRole('article', { name: '收到的消息' });
  expect(within(bubble).getByText(fileName)).toBeVisible();
  expect(within(bubble).getByText('正文说明')).toBeVisible();
  expect(within(bubble).getByText('1.5 KiB')).toBeVisible();
  expect(within(bubble).queryByRole('link')).toBeNull();
  expect(bubble.querySelector('img, video, audio, iframe')).toBeNull();
});

it('should bind a reply to the exact message in the original conversation and keep other drafts separate', async () => {
  const queueTextReply = vi.fn(async () => {});
  const sdk = { ...messaging(), queueTextReply };
  const target = '9007199254741001';
  vi.mocked(sdk.getHistory).mockImplementation(async (conversation) => ({
    messages: conversation === 'dm:41:42' ? [{ authorId: '42', randomId: '-9007199254740995', sequence: target,
      text: 'Bob 的原消息', outgoing: false, timestampMs: 1000 }] : [],
    topSequence: conversation === 'dm:41:42' ? target : '0',
  }));
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  const bob = await screen.findByRole('button', { name: /Bob/ });
  const carol = await screen.findByRole('button', { name: /Carol/ });
  fireEvent.click(bob);
  const source = await screen.findByRole('article', { name: '收到的消息' });
  fireEvent.click(within(source).getByRole('button', { name: '回复这条消息' }));
  expect(screen.getByLabelText('正在回复')).toHaveTextContent('Bob 的原消息');
  expect(screen.getByLabelText('消息', { exact: true })).toHaveFocus();
  fireEvent.change(screen.getByLabelText('消息', { exact: true }), { target: { value: '中文回复' } });

  fireEvent.click(carol);
  await waitFor(() => expect(screen.queryByLabelText('正在回复')).toBeNull());
  fireEvent.change(screen.getByLabelText('消息', { exact: true }), { target: { value: 'Carol 的草稿' } });
  fireEvent.click(bob);
  expect(await screen.findByLabelText('正在回复')).toHaveTextContent('Bob 的原消息');
  expect(screen.getByLabelText('消息', { exact: true })).toHaveValue('中文回复');
  fireEvent.click(screen.getByRole('button', { name: '发送' }));
  await waitFor(() => expect(queueTextReply).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'test-message', target, '中文回复'));
  expect(sdk.queueText).not.toHaveBeenCalled();
  await waitFor(() => expect(screen.queryByLabelText('正在回复')).toBeNull());
  fireEvent.click(carol);
  await waitFor(() => expect(screen.getByLabelText('消息', { exact: true })).toHaveValue('Carol 的草稿'));
});

it('should queue a basic-group reply to the original full-width position and restore it after rejection', async () => {
  // given
  const groupId = '9007199254740993';
  const conversation = `chat:${groupId}`;
  const target = '9007199254741011';
  const queueTextReply = vi.fn(async () => {});
  const sdk = { ...messaging(), queueTextReply, verifyGroup: vi.fn(async () => ({ groupId, title: '协作群' })) };
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [{ groupId, topSequence: target, readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null });
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [{ authorId: '42', randomId: '-9007199254741013', sequence: target,
    text: '群内原文', outgoing: false, timestampMs: 1000 }], topSequence: target });
  vi.mocked(sdk.getDeliveryState).mockResolvedValue({ state: 'rejected', code: 400 });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'group-reply-test' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /协作群/ }));
  const source = await screen.findByRole('article', { name: '收到的消息' });
  fireEvent.click(within(source).getByRole('button', { name: '回复这条消息' }));
  const input = screen.getByLabelText('消息', { exact: true });
  fireEvent.change(input, { target: { value: '群回复草稿' } });

  // when
  fireEvent.keyDown(input, { key: 'Enter' });
  fireEvent.click(await screen.findByRole('button', { name: '编辑重发' }));

  // then
  expect(queueTextReply).toHaveBeenCalledExactlyOnceWith(conversation, 'test-message', target, '群回复草稿');
  expect(sdk.queueText).not.toHaveBeenCalled();
  expect(screen.getByLabelText('正在回复')).toHaveTextContent('群内原文');
  expect(input).toHaveValue('群回复草稿');
  expect(input).toHaveFocus();
});

it('should restore a rejected reply and let only a regular Escape remove its target', async () => {
  const queueTextReply = vi.fn(async () => {});
  const sdk = { ...messaging(), queueTextReply };
  vi.mocked(sdk.getHistory).mockResolvedValue({
    messages: [{ authorId: '42', randomId: '7', sequence: '8', text: '原消息', outgoing: false, timestampMs: 1000 }],
    topSequence: '8',
  });
  vi.mocked(sdk.getDeliveryState).mockResolvedValue({ state: 'rejected', code: 400 });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  fireEvent.click(await screen.findByRole('button', { name: '回复这条消息' }));
  const input = screen.getByLabelText('消息', { exact: true });
  fireEvent.change(input, { target: { value: '等待编辑的回复' } });
  fireEvent.click(screen.getByRole('button', { name: '发送' }));
  fireEvent.click(await screen.findByRole('button', { name: '编辑重发' }));
  expect(screen.getByLabelText('正在回复')).toHaveTextContent('原消息');
  expect(input).toHaveValue('等待编辑的回复');
  expect(input).toHaveFocus();
  fireEvent.compositionEnd(input);
  fireEvent.keyDown(input, { key: 'Escape', keyCode: 229, isComposing: false });
  expect(screen.getByLabelText('正在回复')).toHaveTextContent('原消息');
  expect(input).toHaveValue('等待编辑的回复');
  fireEvent.keyDown(input, { key: 'Escape' });
  expect(screen.queryByLabelText('正在回复')).toBeNull();
  expect(input).toHaveValue('等待编辑的回复');
  expect(queueTextReply).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'test-message', '8', '等待编辑的回复');
});

it('should retain the conversation and draft while the connection recovers and then refresh the timeline', async () => {
  const sdk = messaging();
  let report!: (connected: boolean) => void;
  let sequence = '1';
  const stop = vi.fn();
  vi.mocked(sdk.getHistory).mockImplementation(async () => ({
    messages: [{ authorId: '42', randomId: sequence, sequence, text: `消息 ${sequence}`, outgoing: false, timestampMs: 1000 }],
    topSequence: sequence,
  }));
  const scope = { appId: '901', userId: '41', deviceRef: 'device' };
  const view = render(<PrivateChatWorkspace scope={scope} port={sdk} onLogout={async () => {}}
    subscribeConnectivity={(observed, listener) => { expect(observed).toBe(scope); report = listener; return stop; }} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const timeline = screen.getByRole('log', { name: '聊天记录' });
  expect(await within(timeline).findByText('消息 1')).toBeVisible();
  const composer = screen.getByLabelText('消息', { exact: true });
  fireEvent.change(composer, { target: { value: '保留草稿' } });

  await act(async () => report(false));
  expect(screen.getByText('正在重连…', { exact: true })).toBeVisible();
  expect(within(timeline).getByText('消息 1')).toBeVisible();
  expect(composer).toHaveValue('保留草稿');

  sequence = '2';
  await act(async () => report(true));
  expect(await within(timeline).findByText('消息 2')).toBeVisible();
  expect(screen.getByText('已连接', { exact: true })).toBeVisible();
  expect(composer).toHaveValue('保留草稿');
  view.unmount();
  expect(stop).toHaveBeenCalledOnce();
});

it('should show reconnecting in a mobile conversation while the sidebar is hidden', async () => {
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: true, addEventListener() {}, removeEventListener() {} })));
  onTestFinished(() => { vi.unstubAllGlobals(); });
  let report!: (connected: boolean) => void;
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={messaging()} onLogout={async () => {}}
    subscribeConnectivity={(_scope, listener) => { report = listener; return () => {}; }} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const conversation = screen.getByRole('main', { name: '消息会话' });
  expect(screen.queryByRole('complementary', { name: '消息导航' })).toBeNull();

  await act(async () => report(false));
  expect(within(conversation).getByText('正在重连…', { exact: true })).toBeVisible();

  await act(async () => report(true));
  expect(within(conversation).queryByText('正在重连…', { exact: true })).toBeNull();
  expect(within(conversation).getByText('私聊', { exact: true })).toBeVisible();
});

it('should render a verified group, refresh history on a committed update, and remove the group on revocation', async () => {
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: true, addEventListener() {}, removeEventListener() {} })));
  onTestFinished(() => { vi.unstubAllGlobals(); });
  const groupId = '9007199254740993';
  let emit!: (change?: GroupInvalidation) => void;
  let member = true;
  let sequence = '1';
  const sdk = messaging();
  sdk.verifyGroup = vi.fn(async () => {
    if (!member) throw { kind: 'GroupUnavailable' };
    return { groupId, title: '研发群' };
  });
  vi.mocked(sdk.subscribeChanges).mockImplementation((listener) => { emit = listener; return () => {}; });
  vi.mocked(sdk.getDialogs).mockResolvedValue({
    dialogs: [{ groupId, topSequence: '1', readInbox: '0', readOutbox: '0', unread: 1 },
      { peerId: '42', topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 }],
    nextOffset: null,
  });
  vi.mocked(sdk.getHistory).mockImplementation(async (key) => ({
    messages: key === `chat:${groupId}` ? [{ authorId: '42', randomId: '5', sequence,
      text: sequence === '1' ? '群里第一条' : '收到更新', outgoing: false, timestampMs: 1000 }] : [],
    topSequence: sequence,
  }));
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /研发群/ }));
  const timeline = screen.getByRole('log', { name: '聊天记录' });
  expect(await within(timeline).findByText('群里第一条')).toBeVisible();
  expect(screen.getByText('群聊', { exact: true })).toBeVisible();
  expect(sdk.markRead).not.toHaveBeenCalled();

  sequence = '2';
  await act(async () => emit());
  expect(await within(timeline).findByText('收到更新')).toBeVisible();
  fireEvent.change(screen.getByLabelText('消息', { exact: true }), { target: { value: '群聊发送' } });
  fireEvent.click(screen.getByRole('button', { name: '发送' }));
  await waitFor(() => expect(sdk.queueText).toHaveBeenCalledExactlyOnceWith(`chat:${groupId}`, 'test-message', '群聊发送'));

  member = false;
  await act(async () => emit({ groupId }));
  expect(screen.queryByRole('log', { name: '聊天记录' })).toBeNull();
  expect(screen.queryByRole('button', { name: /研发群/ })).toBeNull();
  expect(screen.getByRole('button', { name: /Bob/ })).toBeVisible();
});

it('should_load_a_later_private_dialog_using_the_sdk_cursor_after_a_page_without_private_dialogs', async () => {
  // given: an initial raw SDK page contained chats that this private view does not show.
  const sdk = messaging();
  const emptyPage = { dialogs: [], nextOffset: 73 };
  const laterPage = { dialogs: [
    { peerId: '42', topSequence: '0', readInbox: '0', readOutbox: '0', unread: 2 },
  ], nextOffset: null };
  vi.mocked(sdk.getDialogs).mockImplementation(async (offset) => offset === 0 ? emptyPage : laterPage);
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);

  // when
  const navigation = screen.getByRole('navigation', { name: '会话列表' });
  const more = await within(navigation).findByRole('button', { name: '加载更多会话' });
  fireEvent.click(more);

  // then
  expect(await within(navigation).findByRole('button', { name: /Bob/ })).toBeVisible();
  expect(within(navigation).getByLabelText('2 条未读')).toBeVisible();
  expect(sdk.getDialogs).toHaveBeenNthCalledWith(2, 73, 50);
  expect(within(navigation).queryByRole('button', { name: '加载更多会话' })).toBeNull();
});

it('should_keep_a_failed_dialog_continuation_retryable_from_the_narrow_conversation_list', async () => {
  // given
  const sdk = messaging();
  const next = vi.fn().mockRejectedValueOnce(new Error('failed to load'))
    .mockResolvedValueOnce({ dialogs: [], nextOffset: null });
  vi.mocked(sdk.getDialogs).mockImplementation(async (offset) => offset === 0
    ? { dialogs: [], nextOffset: 73 }
    : next(offset));
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  const navigation = screen.getByRole('navigation', { name: '会话列表' });
  const more = await within(navigation).findByRole('button', { name: '加载更多会话' });

  // when / then
  fireEvent.click(more);
  expect(await within(navigation).findByRole('alert')).toHaveTextContent('会话加载失败');
  fireEvent.click(within(navigation).getByRole('button', { name: '加载更多会话' }));
  await waitFor(() => {
    expect(within(navigation).queryByRole('alert')).toBeNull();
    expect(next.mock.calls).toEqual([[73], [73]]);
  });
});

it('should_show_received_reply_quotes_as_text_and_keep_missing_original_messages_explicit', async () => {
  // given: only the external messaging port is replaced; original messages are outside this page.
  const sdk = messaging();
  const quote = '<img src=x onerror=alert(1)> 原始片段';
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [
    { authorId: '42', randomId: '8', sequence: '1', text: '带引用的回复', outgoing: false, timestampMs: 1000,
      reply: { authorId: '41', randomId: '9007199254740993', quote: { text: quote, offset: 0 } } },
    { authorId: '42', randomId: '9', sequence: '2', text: '没有片段的回复', outgoing: false, timestampMs: 1001,
      reply: { authorId: '41', randomId: '9007199254740994' } },
  ], topSequence: '2' });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  // when
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const timeline = screen.getByRole('log', { name: '聊天记录' });
  // then
  expect(await within(timeline).findByText(quote)).toBeVisible();
  expect(within(timeline).getByText('原消息内容暂不可用')).toBeVisible();
  expect(within(timeline).getAllByLabelText('引用消息')).toHaveLength(2);
  expect(timeline.querySelector('img')).toBeNull();
  expect(within(timeline).getByText('带引用的回复')).toBeVisible();
  expect(sdk.queueText).not.toHaveBeenCalled();
});

it('should_keep_the_chat_composer_in_the_visual_viewport_and_preserve_focus_and_draft_after_keyboard_resize', async () => {
  const viewport=Object.assign(new EventTarget(),{height:844,offsetTop:0,scale:1});
  vi.stubGlobal('visualViewport',viewport);
  try {
    render(<PrivateChatWorkspace scope={{appId:'901',userId:'41',deviceRef:'device'}} port={messaging()} onLogout={async()=>{}} />);
    fireEvent.click(await screen.findByRole('button',{name:/Bob/}));
    const input=await screen.findByLabelText('消息',{exact:true});
    fireEvent.change(input,{target:{value:'键盘展开时保留草稿'}});
    input.focus();
    const shell=screen.getByRole('main',{name:'消息会话'}).closest<HTMLElement>('.chat-shell')!;
    viewport.height=420;
    viewport.offsetTop=36;
    viewport.dispatchEvent(new Event('resize'));
    await waitFor(()=>expect(shell.style.height).toBe('420px'));
    expect(shell.style.top).toBe('36px');
    expect(input).toHaveValue('键盘展开时保留草稿');
    expect(input).toHaveFocus();
  } finally {vi.unstubAllGlobals();}
});

it('should_preserve_browser_zoom_by_returning_to_css_layout_and_resume_keyboard_tracking_at_normal_scale', async () => {
  const viewport=Object.assign(new EventTarget(),{height:844,offsetTop:0,scale:1});
  vi.stubGlobal('visualViewport',viewport);
  try {
    render(<PrivateChatWorkspace scope={{appId:'901',userId:'41',deviceRef:'device'}} port={messaging()} onLogout={async()=>{}} />);
    fireEvent.click(await screen.findByRole('button',{name:/Bob/}));
    const shell=screen.getByRole('main',{name:'消息会话'}).closest<HTMLElement>('.chat-shell')!;
    await waitFor(()=>expect(shell.style.height).toBe('844px'));
    viewport.scale=2; viewport.height=300; viewport.offsetTop=90;
    viewport.dispatchEvent(new Event('resize'));
    await waitFor(()=>expect(shell.style.height).toBe(''));
    expect(shell.style.top).toBe('');
    viewport.scale=1; viewport.height=420; viewport.offsetTop=20;
    viewport.dispatchEvent(new Event('scroll'));
    await waitFor(()=>expect(shell.style.height).toBe('420px'));
    expect(shell.style.top).toBe('20px');
  } finally {vi.unstubAllGlobals();}
});

it('should_return_to_the_mobile_list_and_restore_each_conversations_unsent_draft', async () => {
  // given
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: true, addEventListener() {}, removeEventListener() {} })));
  const sdk = messaging();
  try {
    render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
    fireEvent.change(await screen.findByLabelText('消息', { exact: true }), { target: { value: '给 Bob 的草稿' } });
    // when
    fireEvent.click(screen.getByRole('button', { name: '返回会话列表' }));
    expect(screen.getByRole('navigation', { name: '会话列表' })).toBeVisible();
    expect(screen.queryByRole('main', { name: '消息会话' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /Carol/ }));
    await waitFor(() => expect(screen.getByLabelText('消息', { exact: true })).toHaveValue(''));
    fireEvent.change(screen.getByLabelText('消息', { exact: true }), { target: { value: '给 Carol 的草稿' } });
    fireEvent.click(screen.getByRole('button', { name: '返回会话列表' }));
    fireEvent.click(screen.getByRole('button', { name: /Bob/ }));
    // then
    await waitFor(() => expect(screen.getByLabelText('消息', { exact: true })).toHaveValue('给 Bob 的草稿'));
    expect(sdk.queueText).not.toHaveBeenCalled();
  } finally { vi.unstubAllGlobals(); }
});

it('should_filter_the_conversation_list_without_sending_or_changing_the_active_conversation', async () => {
  // given
  const sdk = messaging();
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  await screen.findByRole('heading', { name: 'Bob' });
  // when
  fireEvent.change(screen.getByRole('searchbox', { name: '搜索会话' }), { target: { value: '  cArOl  ' } });
  // then
  expect(screen.getByRole('button', { name: /Carol/ })).toBeVisible();
  expect(screen.queryByRole('button', { name: /Bob/ })).toBeNull();
  expect(screen.getByRole('heading', { name: 'Bob' })).toBeVisible();
  expect(sdk.queueText).not.toHaveBeenCalled();
});

it('should submit a sidebar contact search once and clear the filter after opening a verified result', async () => {
  const sdk = messaging();
  vi.mocked(sdk.searchUsers).mockResolvedValue([{ userId: '42', displayName: 'Bob', username: 'bob0000000000042' }]);
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => { delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal; });
  render(<StrictMode><PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} /></StrictMode>);
  const filter = await screen.findByRole('searchbox', { name: '搜索会话' });
  fireEvent.change(filter, { target: { value: '  bob0000000000042  ' } });
  expect(sdk.searchUsers).not.toHaveBeenCalled();

  fireEvent.click(screen.getByRole('button', { name: '搜索用户' }));
  const dialog = within(screen.getByRole('dialog', { name: '新建会话' }));
  expect(dialog.getByRole('searchbox', { name: '搜索用户' })).toHaveValue('bob0000000000042');
  fireEvent.click(await dialog.findByRole('button', { name: '与 Bob 聊天' }));

  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(sdk.searchUsers).toHaveBeenCalledExactlyOnceWith('bob0000000000042');
  expect(sdk.verifyPeer).toHaveBeenCalledWith('42');
  expect(screen.getByRole('heading', { name: 'Bob' })).toBeVisible();
  expect(filter).toHaveValue('');
});

it('should count Unicode code points consistently with the directory when searching from the sidebar', async () => {
  const sdk = messaging();
  vi.mocked(sdk.searchUsers).mockResolvedValue([]);
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => { delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal; });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  const input = screen.getByRole('searchbox', { name: '搜索会话' });

  fireEvent.change(input, { target: { value: '🧪人' } });
  fireEvent.keyDown(input, { key: 'Enter' });
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(sdk.searchUsers).not.toHaveBeenCalled();

  const valid = '🧪'.repeat(64);
  fireEvent.change(input, { target: { value: valid } });
  fireEvent.click(screen.getByRole('button', { name: '搜索用户' }));
  const dialog = within(screen.getByRole('dialog', { name: '新建会话' }));
  expect(dialog.getByRole('searchbox', { name: '搜索用户' })).toHaveValue(valid);
  await waitFor(() => expect(sdk.searchUsers).toHaveBeenCalledExactlyOnceWith(valid));
});

it('should wait for contact-dialog composition and distinguish equal nicknames by username before opening', async () => {
  const sdk = messaging();
  const target = { userId: '43', displayName: '同名同事', username: 'carol00000000043' };
  const other = { userId: '42', displayName: '同名同事', username: 'bob0000000000042' };
  vi.mocked(sdk.searchUsers).mockResolvedValue([other, target]);
  vi.mocked(sdk.verifyPeer).mockImplementation(async (userId) => userId === target.userId ? target : other);
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => { delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal; });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(screen.getByRole('button', { name: '新建会话' }));
  const dialog = within(screen.getByRole('dialog', { name: '新建会话' }));
  const input = dialog.getByRole('searchbox', { name: '搜索用户' });
  const form = input.closest('form')!;

  fireEvent.compositionStart(input);
  fireEvent.change(input, { target: { value: '同名同' } });
  fireEvent.submit(form);
  expect(sdk.searchUsers).not.toHaveBeenCalled();
  fireEvent.compositionEnd(input);
  fireEvent.change(input, { target: { value: target.displayName } });
  fireEvent.submit(form);
  const result = await dialog.findByRole('button', { name: '与 同名同事 聊天', description: '@' + target.username });
  fireEvent.click(result);
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(sdk.searchUsers).toHaveBeenCalledExactlyOnceWith(target.displayName);
  expect(sdk.verifyPeer).toHaveBeenCalledWith(target.userId);
  expect(sdk.getHistory).toHaveBeenCalledExactlyOnceWith('dm:41:43', { limit: 50 });
});

it('should navigate same-name contact results with arrow keys and open the selected account', async () => {
  const sdk = messaging();
  const first = { userId: '42', displayName: '同名同事', username: 'bob0000000000042' };
  const second = { userId: '43', displayName: '同名同事', username: 'carol00000000043' };
  vi.mocked(sdk.searchUsers).mockResolvedValue([first, second]);
  vi.mocked(sdk.getDialogs).mockResolvedValue({ dialogs: [], nextOffset: null });
  vi.mocked(sdk.verifyPeer).mockImplementation(async (userId) => {
    if (userId === first.userId) return first;
    if (userId === second.userId) return second;
    return { userId, displayName: 'Alice' };
  });
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => { delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal; });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  const filter = screen.getByRole('searchbox', { name: '搜索会话' });
  fireEvent.change(filter, { target: { value: first.displayName } });
  fireEvent.keyDown(filter, { key: 'Enter' });
  const dialog = within(screen.getByRole('dialog', { name: '新建会话' }));
  const query = dialog.getByRole('searchbox', { name: '搜索用户' });
  const firstResult = await dialog.findByRole('button', { name: '与 同名同事 聊天', description: '@' + first.username });
  const secondResult = dialog.getByRole('button', { name: '与 同名同事 聊天', description: '@' + second.username });
  query.focus();

  fireEvent.keyDown(query, { key: 'ArrowDown', isComposing: true });
  expect(query).toHaveFocus();
  fireEvent.keyDown(query, { key: 'ArrowDown', shiftKey: true });
  expect(query).toHaveFocus();
  fireEvent.keyDown(query, { key: 'ArrowDown' });
  expect(firstResult).toHaveFocus();
  fireEvent.keyDown(firstResult, { key: 'ArrowDown' });
  expect(secondResult).toHaveFocus();
  fireEvent.keyDown(secondResult, { key: 'ArrowDown' });
  expect(query).toHaveFocus();
  fireEvent.keyDown(query, { key: 'ArrowUp' });
  expect(secondResult).toHaveFocus();
  fireEvent.keyDown(secondResult, { key: 'ArrowUp' });
  expect(firstResult).toHaveFocus();
  fireEvent.keyDown(firstResult, { key: 'ArrowUp' });
  expect(query).toHaveFocus();

  fireEvent.keyDown(query, { key: 'ArrowUp' });
  expect(secondResult).toHaveFocus();
  const lookupsBeforeSelection = vi.mocked(sdk.verifyPeer).mock.calls.length;
  fireEvent.click(secondResult);
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(sdk.searchUsers).toHaveBeenCalledExactlyOnceWith(first.displayName);
  expect(vi.mocked(sdk.verifyPeer).mock.calls.slice(lookupsBeforeSelection)).toEqual([[second.userId]]);
  expect(sdk.getHistory).toHaveBeenCalledExactlyOnceWith('dm:41:43', { limit: 50 });
  expect(filter).toHaveValue('');
});

it('should wait for Chinese composition to finish before Enter searches and retain the filter on cancel', async () => {
  const sdk = messaging();
  vi.mocked(sdk.searchUsers).mockResolvedValue([]);
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => { delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal; });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  const filter = await screen.findByRole('searchbox', { name: '搜索会话' });
  fireEvent.change(filter, { target: { value: '甲乙' } });
  fireEvent.keyDown(filter, { key: 'Enter' });
  expect(screen.queryByRole('dialog')).toBeNull();
  fireEvent.compositionStart(filter);
  fireEvent.change(filter, { target: { value: '甲乙丙' } });
  fireEvent.keyDown(filter, { key: 'Enter' });
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(sdk.searchUsers).not.toHaveBeenCalled();

  fireEvent.compositionEnd(filter);
  fireEvent.keyDown(filter, { key: 'Enter' });
  const dialog = within(screen.getByRole('dialog', { name: '新建会话' }));
  await dialog.findByText('没有找到用户，请检查用户名或昵称。');
  fireEvent.click(dialog.getByRole('button', { name: '取消' }));
  expect(sdk.searchUsers).toHaveBeenCalledExactlyOnceWith('甲乙丙');
  expect(filter).toHaveValue('甲乙丙');
});

it('should keep IME candidate confirmation from opening or submitting contact search', async () => {
  const sdk = messaging();
  vi.mocked(sdk.searchUsers).mockResolvedValue([]);
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => { delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal; });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  const filter = screen.getByRole('searchbox', { name: '搜索会话' });
  fireEvent.change(filter, { target: { value: '甲乙丙' } });
  fireEvent.compositionEnd(filter);
  fireEvent.keyDown(filter, { key: 'Enter', keyCode: 229, isComposing: false });
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(sdk.searchUsers).not.toHaveBeenCalled();

  fireEvent.click(screen.getByRole('button', { name: '新建会话' }));
  const query = within(screen.getByRole('dialog', { name: '新建会话' })).getByRole('searchbox');
  fireEvent.change(query, { target: { value: '甲乙丙' } });
  fireEvent.compositionEnd(query);
  expect(fireEvent.keyDown(query, { key: 'Enter', keyCode: 229, isComposing: false })).toBe(false);
  expect(fireEvent.keyDown(query, { key: 'Enter', keyCode: 13 })).toBe(true);
  fireEvent.submit(query.closest('form')!);
  await waitFor(() => expect(sdk.searchUsers).toHaveBeenCalledExactlyOnceWith('甲乙丙'));
});

it('should_keep_the_composer_focused_after_a_successful_send_without_submitting_ime_or_shift_enter', async () => {
  // given
  const sdk = messaging();
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const input = await screen.findByLabelText('消息', { exact: true });
  fireEvent.change(input, { target: { value: '中文输入法' } });
  fireEvent.compositionStart(input);
  fireEvent.keyDown(input, { key: 'Enter', code: 'Enter' });
  expect(sdk.queueText).not.toHaveBeenCalled();
  fireEvent.compositionEnd(input);
  fireEvent.keyDown(input, { key: 'Enter', code: 'Enter', shiftKey: true });
  expect(sdk.queueText).not.toHaveBeenCalled();
  // when
  const send = screen.getByRole('button', { name: '发送' });
  send.focus();
  fireEvent.click(send);
  // then
  await waitFor(() => expect(input).toHaveValue(''));
  expect(sdk.queueText).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'test-message', '中文输入法');
  expect(input).toHaveFocus();
});

it('should retry an uncertain text submission by its original ID while retaining a later draft', async () => {
  const sdk = messaging();
  vi.mocked(sdk.createClientMessageId).mockReturnValueOnce('original-id').mockReturnValue('different-id');
  vi.mocked(sdk.queueText).mockRejectedValueOnce(new Error('receipt lost after persistence')).mockResolvedValue(undefined);
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const draft = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(draft, { target: { value: '原始消息' } });
  fireEvent.click(screen.getByRole('button', { name: '发送' }));

  const pending = within(await screen.findByRole('article', { name: '提交结果待确认的消息' }));
  expect(pending.getByText('原始消息')).toBeVisible();
  expect(draft).toHaveValue('');
  fireEvent.change(draft, { target: { value: '另一条还在编辑的草稿' } });
  fireEvent.click(pending.getByRole('button', { name: '重试发送' }));

  await waitFor(() => expect(screen.queryByRole('article', { name: '提交结果待确认的消息' })).toBeNull());
  expect(vi.mocked(sdk.queueText).mock.calls).toEqual([
    ['dm:41:42', 'original-id', '原始消息'], ['dm:41:42', 'original-id', '原始消息'],
  ]);
  expect(sdk.createClientMessageId).toHaveBeenCalledOnce();
  expect(draft).toHaveValue('另一条还在编辑的草稿');
});

it('should retain the composer draft when the SDK explicitly rejects the input before enqueueing it', async () => {
  const sdk = messaging();
  vi.mocked(sdk.queueText).mockRejectedValueOnce({ kind: 'InvalidInput' });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const draft = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(draft, { target: { value: '等我修改的草稿' } });
  fireEvent.click(screen.getByRole('button', { name: '发送' }));
  await screen.findByRole('alert');
  expect(draft).toHaveValue('等我修改的草稿');
  expect(screen.queryByRole('article', { name: '提交结果待确认的消息' })).toBeNull();
  expect(sdk.getDeliveryState).not.toHaveBeenCalled();
});

it('should_let_the_user_restore_a_server_rejected_message_to_its_own_empty_draft', async () => {
  // given: the SDK durably accepts the request, then records a terminal rejection.
  const sdk = messaging();
  vi.mocked(sdk.getDeliveryState).mockResolvedValue({ state: 'rejected', code: 403 });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const input = await screen.findByLabelText('消息', { exact: true });
  fireEvent.change(input, { target: { value: '请保留这条被拒绝的消息' } });
  fireEvent.click(screen.getByRole('button', { name: '发送' }));
  const failed = await screen.findByRole('article', { name: '发送失败的消息' });
  expect(within(failed).getByText('请保留这条被拒绝的消息')).toBeVisible();
  expect(input).toHaveValue('');

  // when: another conversation has its own draft, and the rejected text stays with Bob.
  fireEvent.click(screen.getByRole('button', { name: /Carol/ }));
  const carolInput = screen.getByLabelText('消息', { exact: true });
  fireEvent.change(carolInput, { target: { value: 'Carol 的草稿' } });
  expect(screen.queryByRole('article', { name: '发送失败的消息' })).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: /Bob/ }));
  const bobInput = screen.getByLabelText('消息', { exact: true });
  const restore = await screen.findByRole('button', { name: '编辑重发' });
  fireEvent.change(bobInput, { target: { value: '稍后处理的 Bob 草稿' } });
  expect(restore).toBeDisabled();
  fireEvent.change(bobInput, { target: { value: '' } });
  fireEvent.click(restore);

  // then: the user can edit the original text without queuing a second send.
  expect(bobInput).toHaveValue('请保留这条被拒绝的消息');
  expect(bobInput).toHaveFocus();
  expect(screen.queryByRole('article', { name: '发送失败的消息' })).toBeNull();
  expect(sdk.queueText).toHaveBeenCalledExactlyOnceWith('dm:41:42', 'test-message', '请保留这条被拒绝的消息');
  fireEvent.click(screen.getByRole('button', { name: /Carol/ }));
  expect(screen.getByLabelText('消息', { exact: true })).toHaveValue('Carol 的草稿');
});

it('should_search_public_users_and_open_a_verified_result_without_exchanging_contact_codes', async () => {
  // given
  const sdk = messaging();
  vi.mocked(sdk.searchUsers).mockResolvedValue([{ userId: '42', displayName: 'Bob', username: 'bob0000000000042' }]);
  vi.mocked(sdk.verifyPeer).mockImplementation(async (userId) => ({ userId, displayName: userId === '42' ? 'Bob' : 'Alice', username: userId === '42' ? 'bob0000000000042' : 'alice00000000041' }));
  Object.defineProperty(HTMLDialogElement.prototype, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', ''); } });
  onTestFinished(() => { delete (HTMLDialogElement.prototype as Partial<HTMLDialogElement>).showModal; });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(screen.getByRole('button', { name: '新建会话' }));
  // when
  fireEvent.change(screen.getByRole('searchbox', { name: '搜索用户' }), { target: { value: 'bob0000000000042' } });
  fireEvent.click(screen.getByRole('button', { name: '搜索' }));
  fireEvent.click(await screen.findByRole('button', { name: '与 Bob 聊天' }));
  // then
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(screen.getByRole('heading', { name: 'Bob' })).toBeVisible();
  expect(sdk.searchUsers).toHaveBeenCalledWith('bob0000000000042');
  expect(sdk.verifyPeer).toHaveBeenCalledWith('42');
  expect(screen.queryByLabelText('我的联系码')).toBeNull();
});

it('should_reveal_the_hidden_mobile_conversation_list_when_the_keyboard_skip_link_is_activated', async () => {
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: true, addEventListener() {}, removeEventListener() {} })));
  try {
    render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={messaging()} onLogout={async () => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
    await screen.findByRole('main', { name: '消息会话' });
    fireEvent.click(screen.getByRole('link', { name: '跳转到会话列表' }));
    expect(screen.getByRole('navigation', { name: '会话列表' })).toBeVisible();
    await waitFor(() => expect(screen.getByRole('button', { name: /Bob/ })).toHaveFocus());
  } finally { vi.unstubAllGlobals(); }
});

it('should_load_earlier_messages_from_the_chat_timeline_and_show_the_confirmed_beginning', async () => {
  const sdk = messaging();
  const message = (sequence: string,text: string) => ({authorId:'42',randomId:sequence,sequence,text,outgoing:false,timestampMs:1000});
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({messages:[message('2','Latest')],topSequence:'2'})
    .mockResolvedValueOnce({messages:[message('1','Earlier')],topSequence:'2'});
  render(<PrivateChatWorkspace scope={{appId:'901',userId:'41',deviceRef:'device'}} port={sdk} onLogout={async()=>{}} />);
  fireEvent.click(await screen.findByRole('button',{name:/Bob/}));
  await within(screen.getByRole('log',{name:'聊天记录'})).findByText('Latest');
  // when
  fireEvent.click(screen.getByRole('button',{name:'加载更早消息'}));
  // then
  await screen.findByText('Earlier');
  const history = screen.getByRole('log',{name:'聊天记录'}).textContent!;
  expect(history.indexOf('Earlier')).toBeLessThan(history.indexOf('Latest'));
  expect(screen.getByText('已到会话开头')).toBeVisible();
  expect(screen.queryByRole('button',{name:'加载更早消息'})).toBeNull();
});

it('should_keep_keyboard_focus_in_the_timeline_when_loading_the_first_page_removes_the_paging_button', async () => {
  // given
  const sdk = messaging();
  const message = (sequence: string) => ({authorId:'42',randomId:sequence,sequence,text:`Message ${sequence}`,outgoing:false,timestampMs:1000});
  vi.mocked(sdk.getHistory).mockResolvedValueOnce({messages:[message('2')],topSequence:'2'})
    .mockResolvedValueOnce({messages:[message('1')],topSequence:'2'});
  render(<PrivateChatWorkspace scope={{appId:'901',userId:'41',deviceRef:'device'}} port={sdk} onLogout={async()=>{}} />);
  fireEvent.click(await screen.findByRole('button',{name:/Bob/}));
  const button = await screen.findByRole('button',{name:'加载更早消息'});
  button.focus();
  // when
  fireEvent.click(button);
  await screen.findByText('已到会话开头');
  // then
  expect(screen.getByRole('log',{name:'聊天记录'})).toHaveFocus();
});

it('should_focus_the_exact_loaded_reply_target_without_switching_conversations_or_sending', async () => {
  // given: two authors reused the same random ID and the nearby message differs by only one digit.
  const sdk = messaging();
  const targetId = '9007199254740993';
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [
    { authorId: '42', randomId: '9007199254740992', sequence: '1', text: '相邻编号', outgoing: false, timestampMs: 1000 },
    { authorId: '41', randomId: targetId, sequence: '2', text: '同编号的其他作者', outgoing: true, timestampMs: 1001 },
    { authorId: '42', randomId: targetId, sequence: '3', text: '原消息正文', outgoing: false, timestampMs: 1002 },
    { authorId: '41', randomId: '10', sequence: '4', text: '我的回复', outgoing: true, timestampMs: 1003,
      reply: { authorId: '42', randomId: targetId, quote: { text: '原消息片段', offset: 0 } } },
    { authorId: '42', randomId: '11', sequence: '5', text: '页外原消息的回复', outgoing: false, timestampMs: 1004,
      reply: { authorId: '41', randomId: '15', quote: { text: '页外片段', offset: 0 } } },
  ], topSequence: '5' });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const timeline = screen.getByRole('log', { name: '聊天记录' });
  const input = screen.getByLabelText('消息', { exact: true });
  fireEvent.change(input, { target: { value: '保留这段草稿' } });

  // when
  fireEvent.click(await within(timeline).findByRole('button', { name: '跳转到原消息：原消息片段' }));

  // then
  expect(within(timeline).getByText('原消息正文').closest('article')).toHaveFocus();
  expect(within(timeline).getByText('页外片段')).toBeVisible();
  expect(within(timeline).getByRole('button', { name: /页外片段/ })).toBeVisible();
  expect(screen.getByRole('heading', { name: 'Bob' })).toBeVisible();
  expect(input).toHaveValue('保留这段草稿');
  expect(sdk.queueText).not.toHaveBeenCalled();
});

it('should locate a quoted message in earlier pages by its full author and signed message key', async () => {
  const sdk = messaging();
  const target = { authorId: '41', randomId: '-9007199254740993', sequence: '9007199254740994', text: '更早的原消息', outgoing: true, timestampMs: 1000 };
  const collision = { ...target, authorId: '42', sequence: '9007199254741044', text: '另一个作者的相同消息标识', outgoing: false };
  const neighbor = { ...collision, randomId: '21', sequence: '9007199254740995', text: '原消息旁的入站消息' };
  const reply = { ...collision, sequence: '9007199254741094', randomId: '17', text: '引用较早的回复',
    reply: { authorId: target.authorId, randomId: target.randomId, quote: { text: '原消息片段', offset: 0 } } };
  vi.mocked(sdk.getHistory).mockImplementation(async (_conversation, query) => {
    if (query.before === reply.sequence) return { messages: [collision], topSequence: reply.sequence };
    if (query.before === collision.sequence) return { messages: [target, neighbor], topSequence: reply.sequence };
    return { messages: [reply], topSequence: reply.sequence };
  });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  const draft = screen.getByLabelText('消息', { exact: true });
  fireEvent.change(draft, { target: { value: '阅读历史时的草稿' } });
  const timeline = within(screen.getByRole('log', { name: '聊天记录' }));
  vi.mocked(sdk.markRead).mockClear();
  fireEvent.click(await timeline.findByRole('button', { name: '跳转到原消息：原消息片段' }));
  const original = await timeline.findByText(target.text);
  await waitFor(() => expect(original.closest('article')).toHaveFocus());
  expect(sdk.getHistory).toHaveBeenNthCalledWith(2, 'dm:41:42', { before: reply.sequence, limit: 50 });
  expect(sdk.getHistory).toHaveBeenNthCalledWith(3, 'dm:41:42', { before: collision.sequence, limit: 50 });
  expect(timeline.queryByText(collision.text)).toBeNull();
  expect(draft).toHaveValue('阅读历史时的草稿');
  expect(sdk.markRead).not.toHaveBeenCalled();
  expect(sdk.queueText).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('button', { name: '返回最新' }));
  expect(await timeline.findByText(reply.text)).toBeVisible();
});

it('should keep the current timeline when an earlier quote lookup is cancelled', async () => {
  const sdk = messaging();
  const target = { authorId: '41', randomId: '1', sequence: '2', text: '迟到的原消息', outgoing: true, timestampMs: 1000 };
  const reply = { ...target, authorId: '42', sequence: '55', randomId: '2', text: '仍可见的回复', outgoing: false,
    reply: { authorId: target.authorId, randomId: target.randomId } };
  let complete!: () => void;
  vi.mocked(sdk.getHistory).mockImplementation(async (_conversation, query) => {
    if (query.before) await new Promise<void>((resolve) => { complete = resolve; });
    return { messages: [query.before ? target : reply], topSequence: reply.sequence };
  });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  fireEvent.click(await screen.findByRole('button', { name: '跳转到原消息：原消息内容暂不可用' }));
  await waitFor(() => expect(complete).toBeTypeOf('function'));
  fireEvent.click(screen.getByRole('button', { name: '取消查找原消息' }));
  await act(async () => complete());
  const timeline = within(screen.getByRole('log', { name: '聊天记录' }));
  expect(timeline.getByText(reply.text)).toBeVisible();
  expect(timeline.queryByText(target.text)).toBeNull();
  expect(screen.queryByRole('button', { name: '返回最新' })).toBeNull();
});

it('should report an unavailable quote if the history cursor cannot move farther back', async () => {
  const sdk = messaging();
  const reply = { authorId: '42', randomId: '2', sequence: '55', text: '只有引用的消息', outgoing: false, timestampMs: 1000,
    reply: { authorId: '41', randomId: '1' } };
  vi.mocked(sdk.getHistory).mockResolvedValue({ messages: [reply], topSequence: reply.sequence });
  render(<PrivateChatWorkspace scope={{ appId: '901', userId: '41', deviceRef: 'device' }} port={sdk} onLogout={async () => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /Bob/ }));
  fireEvent.click(await screen.findByRole('button', { name: '跳转到原消息：原消息内容暂不可用' }));
  expect(await screen.findByText('当前历史中找不到原消息。')).toHaveAttribute('role', 'status');
  expect(sdk.getHistory).toHaveBeenCalledTimes(2);
  expect(within(screen.getByRole('log', { name: '聊天记录' })).getByText(reply.text)).toBeVisible();
});
