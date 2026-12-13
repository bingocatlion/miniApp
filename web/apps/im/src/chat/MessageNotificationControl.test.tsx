import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { expect, it, onTestFinished, vi } from 'vitest';
import { MessageNotificationControl } from './MessageNotificationControl';
import type { IncomingMessageNotice } from './contracts';

it('should suppress repeated, stale and unrelated notices and disarm a click when the account closes', async () => {
  // given
  class TestNotification extends EventTarget {
    static permission = 'granted';
    close = vi.fn();
    constructor() { super(); shown.push(this); }
  }
  const shown: TestNotification[] = [];
  const scope = { appId: '901', userId: '41', deviceRef: 'notice-lifecycle-device' };
  const unsubscribe = vi.fn();
  const open = vi.fn();
  let incoming: (notice: IncomingMessageNotice) => void = () => {};
  const subscribe = (listener: (notice: IncomingMessageNotice) => void) => { incoming = listener; return unsubscribe; };
  const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
  vi.stubGlobal('Notification', TestNotification);
  vi.stubGlobal('isSecureContext', true);
  onTestFinished(() => {
    visibility.mockRestore(); vi.unstubAllGlobals();
    for (const key of Object.keys(localStorage)) if (key.includes(scope.deviceRef)) localStorage.removeItem(key);
  });
  const view = render(<MessageNotificationControl scope={scope} connected subscribe={subscribe} onOpen={open} />);
  fireEvent.click(screen.getByRole('button', { name: '开启消息通知' }));
  await screen.findByRole('button', { name: '关闭消息通知' });

  // when
  const message: IncomingMessageNotice = { kind: 'private', id: '42', appId: '901', authorId: '42', sequence: '7', sentAt: Date.now() };
  act(() => {
    incoming({ ...message, appId: '902' });
    incoming({ ...message, authorId: scope.userId });
    incoming({ ...message, sentAt: message.sentAt - 120_000 });
    incoming(message);
    incoming(message);
  });
  view.unmount();
  act(() => {
    incoming({ ...message, sequence: '8' });
    shown[0]?.dispatchEvent(new Event('click', { cancelable: true }));
  });

  // then
  expect(shown).toHaveLength(1);
  expect(shown[0].close).toHaveBeenCalledOnce();
  expect(unsubscribe).toHaveBeenCalledOnce();
  expect(open).not.toHaveBeenCalled();
});

it('should keep the feature off after a browser denies the opt-in', async () => {
  // given
  const notices = vi.fn();
  Object.assign(notices, { permission: 'default', requestPermission: vi.fn(async () => 'denied') });
  vi.stubGlobal('Notification', notices);
  vi.stubGlobal('isSecureContext', true);
  onTestFinished(() => { vi.unstubAllGlobals(); });
  const subscribe = vi.fn(() => () => {});
  const scope = { appId: '901', userId: '41', deviceRef: 'notification-denied' };
  render(<MessageNotificationControl scope={scope} connected subscribe={subscribe} onOpen={() => {}} />);

  // when
  fireEvent.click(screen.getByRole('button', { name: '开启消息通知' }));

  // then
  await waitFor(() => expect(screen.getByText('请在浏览器设置中允许消息通知')).toBeVisible());
  expect(subscribe).not.toHaveBeenCalled();
  expect(notices).not.toHaveBeenCalled();
});

it('should persist page and closed-page opt-in only after the browser subscription succeeds', async () => {
  const notices = Object.assign(vi.fn(), { permission: 'granted' });
  vi.stubGlobal('Notification', notices);
  vi.stubGlobal('isSecureContext', true);
  const enable = vi.fn().mockRejectedValueOnce(new Error('provider unavailable')).mockResolvedValueOnce(undefined);
  const disable = vi.fn().mockResolvedValue(undefined);
  const background = { prepare: vi.fn().mockResolvedValue({ enabled: false, enable, disable }) };
  const scope = { appId: '901', userId: '41', deviceRef: 'notification-background' };
  onTestFinished(() => {
    vi.unstubAllGlobals();
    for (const key of Object.keys(localStorage)) if (key.includes(scope.deviceRef)) localStorage.removeItem(key);
  });
  const props = { scope, connected: true, subscribe: () => () => {}, onOpen: () => {}, background };
  render(<MessageNotificationControl {...props} />);
  await waitFor(() => expect(screen.getByRole('button', { name: '开启消息通知' })).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: '开启消息通知' }));
  await screen.findByText('消息通知设置失败，请重试。');
  expect(enable).toHaveBeenCalledTimes(1);
  expect(screen.getByRole('button', { name: '开启消息通知' })).toBeEnabled();
  fireEvent.click(screen.getByRole('button', { name: '开启消息通知' }));
  fireEvent.click(await screen.findByRole('button', { name: '关闭消息通知' }));
  await screen.findByRole('button', { name: '开启消息通知' });
  expect(enable).toHaveBeenCalledTimes(2);
  expect(disable).toHaveBeenCalledTimes(1);
});

it('should retain a shared opt-out despite an earlier push preparation completing late', async () => {
  const scope = { appId: '901', userId: '41', deviceRef: 'notification-shared-device' };
  const key = `mp-im-desktop-notices:${JSON.stringify([scope.appId, scope.userId, scope.deviceRef])}`;
  const grant = { enabled: true, enable: vi.fn(), disable: vi.fn() };
  let finishOriginal!: (value: typeof grant) => void;
  const original = new Promise<typeof grant>((resolve) => { finishOriginal = resolve; });
  const prepare = vi.fn().mockReturnValueOnce(original).mockResolvedValue(grant);
  vi.stubGlobal('Notification', Object.assign(vi.fn(), { permission: 'granted' }));
  vi.stubGlobal('isSecureContext', true);
  localStorage.setItem(key, '1');
  onTestFinished(() => { localStorage.removeItem(key); vi.unstubAllGlobals(); });
  render(<MessageNotificationControl scope={scope} connected subscribe={() => () => {}} onOpen={() => {}} background={{ prepare }} />);
  expect(prepare).toHaveBeenCalledOnce();

  act(() => {
    localStorage.removeItem(key);
    window.dispatchEvent(new StorageEvent('storage', { key, oldValue: '1', newValue: null, storageArea: localStorage }));
  });
  await act(() => { finishOriginal(grant); });
  await waitFor(() => expect(screen.getByRole('button', { name: '开启消息通知' })).toBeEnabled());
  expect(prepare).toHaveBeenCalledTimes(2);
  expect(grant.disable).not.toHaveBeenCalled();

  act(() => {
    window.dispatchEvent(new StorageEvent('storage', { key: `${key}-unrelated`, newValue: '1', storageArea: localStorage }));
  });
  expect(prepare).toHaveBeenCalledTimes(2);
  expect(screen.getByRole('button', { name: '开启消息通知' })).toBeEnabled();

  act(() => {
    localStorage.setItem(key, '1');
    window.dispatchEvent(new StorageEvent('storage', { key, newValue: '1', storageArea: localStorage }));
  });
  await waitFor(() => expect(screen.getByRole('button', { name: '关闭消息通知' })).toBeEnabled());
  expect(prepare).toHaveBeenCalledTimes(3);
  expect(grant.enable).not.toHaveBeenCalled();
});

it('should silence existing and new notifications immediately and preserve a retry after reopening', async () => {
  const notices: TestNotification[] = [];
  class TestNotification extends EventTarget {
    static permission = 'granted';
    close = vi.fn();
    constructor() { super(); notices.push(this); }
  }
  const scope = { appId: '901', userId: '41', deviceRef: 'notification-disable-recovery' };
  const key = `mp-im-desktop-notices:${JSON.stringify([scope.appId, scope.userId, scope.deviceRef])}`;
  const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
  vi.stubGlobal('Notification', TestNotification);
  vi.stubGlobal('isSecureContext', true);
  localStorage.setItem(key, '1');
  onTestFinished(() => { visibility.mockRestore(); localStorage.removeItem(key); vi.unstubAllGlobals(); });
  let failDisable!: (error: Error) => void;
  const pending = new Promise<void>((_resolve, reject) => { failDisable = reject; });
  const disable = vi.fn().mockReturnValueOnce(pending).mockResolvedValueOnce(undefined);
  const background = { prepare: vi.fn().mockResolvedValue({ enabled: true, enable: vi.fn(), disable }) };
  let receive!: (notice: IncomingMessageNotice) => void;
  const onOpen = vi.fn();
  const props = { scope, connected: true, background, onOpen, subscribe: (callback: typeof receive) => {
    receive = callback;
    return () => {};
  } };
  const message: IncomingMessageNotice = {
    kind: 'private', id: '42', appId: '901', authorId: '42', sequence: '11', sentAt: Date.now(),
  };

  const view = render(<MessageNotificationControl {...props} />);
  await waitFor(() => expect(screen.getByRole('button', { name: '关闭消息通知' })).toBeEnabled());
  act(() => receive(message));
  expect(notices).toHaveLength(1);
  fireEvent.click(screen.getByRole('button', { name: '关闭消息通知' }));
  expect(disable).toHaveBeenCalledOnce();
  expect(localStorage.getItem(key)).not.toEqual('1');
  expect(notices[0].close).toHaveBeenCalledOnce();
  act(() => {
    notices[0].dispatchEvent(new Event('click', { cancelable: true }));
    receive({ ...message, sequence: '12' });
  });
  expect(onOpen).not.toHaveBeenCalled();
  expect(notices).toHaveLength(1);

  await act(() => failDisable(new Error('acknowledgment unavailable')));
  expect(screen.getByRole('button', { name: '重试关闭后台通知' })).toBeEnabled();
  view.unmount();
  render(<MessageNotificationControl {...props} />);
  await waitFor(() => expect(screen.getByRole('button', { name: '重试关闭后台通知' })).toBeEnabled());
  expect(screen.queryByRole('button', { name: '关闭消息通知' })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: '重试关闭后台通知' }));
  await waitFor(() => expect(screen.queryByRole('button', { name: '重试关闭后台通知' })).not.toBeInTheDocument());
  expect(disable).toHaveBeenCalledTimes(2);
  expect(screen.getByRole('button', { name: '开启消息通知' })).toBeEnabled();
});

it('should preserve a newer choice to enable notifications during an earlier opt-out', async () => {
  const scope = { appId: '901', userId: '41', deviceRef: 'notification-disable-concurrency' };
  const key = `mp-im-desktop-notices:${JSON.stringify([scope.appId, scope.userId, scope.deviceRef])}`;
  vi.stubGlobal('Notification', Object.assign(vi.fn(), { permission: 'granted' }));
  vi.stubGlobal('isSecureContext', true);
  localStorage.setItem(key, '1');
  onTestFinished(() => { localStorage.removeItem(key); vi.unstubAllGlobals(); });
  let acknowledge!: () => void;
  const pending = new Promise<void>((resolve) => { acknowledge = resolve; });
  const disable = vi.fn().mockReturnValue(pending);
  const prepare = vi.fn().mockResolvedValue({ enabled: true, disable, enable: vi.fn() });
  render(<MessageNotificationControl scope={scope} connected subscribe={() => () => {}} onOpen={() => {}} background={{ prepare }} />);
  const turnOff = () => screen.getByRole('button', { name: '关闭消息通知' });
  await waitFor(() => expect(turnOff()).toBeEnabled());
  fireEvent.click(turnOff());
  expect(disable).toHaveBeenCalledOnce();
  act(() => {
    const oldValue = localStorage.getItem(key);
    localStorage.setItem(key, '1');
    window.dispatchEvent(new StorageEvent('storage', { key, oldValue, newValue: '1', storageArea: localStorage }));
  });
  await act(() => acknowledge());
  await waitFor(() => expect(turnOff()).toBeEnabled());
  expect(localStorage.getItem(key)).toEqual('1');
  expect(screen.queryByRole('button', { name: '重试关闭后台通知' })).not.toBeInTheDocument();
});
