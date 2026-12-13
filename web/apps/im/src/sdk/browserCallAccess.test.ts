import { expect, it, vi } from 'vitest';
import type { Wire2P2pCall } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call';
import { BrowserCallAccessOwner, type BrowserCallConnection } from './browserCallAccess';

/** Stubs the generated SDK boundary for one verified device. */
function connection(): BrowserCallConnection {
  return {
    scope: { appId: '7', userId: '9007199254740993', deviceRef: 'dev_9007199254740995' },
    subscribe: vi.fn(), register: vi.fn(), pull: vi.fn(), list: vi.fn(), open: vi.fn(), getGrant: vi.fn(),
  };
}

/** Creates a handle whose free operation can be observed independently of media capture. */
function callWire(): Wire2P2pCall {
  return { invite: vi.fn(), answer: vi.fn(), sendIce: vi.fn(), reject: vi.fn(), hangup: vi.fn(), free: vi.fn() };
}

it('should free late handles and retire current media on same-device reconnection', async () => {
  const first = connection();
  const second = connection();
  const third = connection();
  const lateWire = callWire();
  const activeWire = callWire();
  let finish!: (wire: Wire2P2pCall) => void;
  vi.mocked(first.open).mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
  vi.mocked(second.open).mockResolvedValue(activeWire);
  const calls = new BrowserCallAccessOwner(first, { seal: vi.fn(), open: vi.fn() });
  const peer = { appId: '7', accountId: '9007199254740994', deviceId: '9007199254740996' };
  const events = { onTrack: vi.fn(), onError: vi.fn() };
  const opened = calls.openCall('call-1', peer, events);
  const rejected = expect(opened).rejects.toThrow('The IM call connection changed');
  await calls.replaceConnection(second);
  finish(lateWire);
  await rejected;
  expect(lateWire.free).toHaveBeenCalledOnce();
  expect(first.open).toHaveBeenCalledWith('call-1', peer.accountId, peer.deviceId);
  const active = await calls.openCall('call-2', peer, events);
  expect(active.isOpen()).toBe(true);
  await expect(calls.openCall('call-3', peer, events)).rejects.toThrow('cannot open this call');
  await expect(calls.replaceConnection({ ...third, scope: { ...third.scope, deviceRef: 'dev_32' } }))
    .rejects.toThrow('The IM call account changed');
  expect(active.isOpen()).toBe(true);
  await calls.replaceConnection(third);
  expect(active.isOpen()).toBe(false);
  expect(activeWire.free).toHaveBeenCalledOnce();
  await calls.close();
  await expect(calls.openCall('call-4', peer, events)).rejects.toThrow('The IM call connection changed');
  expect(third.open).not.toHaveBeenCalled();
});

it('should advertise only after key preparation and only on the current connection', async () => {
  const first = connection();
  const second = connection();
  for (const source of [first, second]) {
    vi.mocked(source.subscribe).mockResolvedValue({ recv: () => new Promise(() => {}), close: vi.fn(), free: vi.fn() });
    vi.mocked(source.pull).mockResolvedValue({ items: [], readCallEvent: vi.fn(), acknowledge: vi.fn(), free: vi.fn() });
    vi.mocked(source.register).mockResolvedValue({ endpointId: 'browser-relay', expiresAt: `${Date.now() + 60_000}`,
      unregister: vi.fn().mockResolvedValue(true), free: vi.fn() });
  }
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => { finish = resolve; });
  const prepare = vi.fn(() => pending);
  const calls = new BrowserCallAccessOwner(first, { prepare, seal: vi.fn(), open: vi.fn() });
  calls.listen({ onEvent: vi.fn(), onError: vi.fn() });
  try {
    await vi.waitFor(() => expect(prepare).toHaveBeenCalledOnce());
    expect(first.register).not.toHaveBeenCalled();
    await calls.replaceConnection(second);
    await vi.waitFor(() => expect(prepare).toHaveBeenCalledTimes(2));
    expect(second.register).not.toHaveBeenCalled();
    finish();
    await vi.waitFor(() => expect(second.register).toHaveBeenCalledOnce());
    expect(first.register).not.toHaveBeenCalled();
  } finally { finish(); await calls.close(); }
});
