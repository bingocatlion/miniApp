import { afterEach, expect, it, vi } from 'vitest';
import type { Wire2P2pCallEvent } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call-events';
import type { Wire2P2pMailboxBatch } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-mailbox';
import { BrowserCallLink } from './browserCallLink';

afterEach(() => vi.useRealTimers());

it('should renew the current endpoint, confirm only processed offline items, and release the original link', async () => {
  vi.useFakeTimers();
  const terminal: Wire2P2pCallEvent = { kind: 'terminal', callId: 'call-1', state: 'ended' };
  const unrelated: Wire2P2pCallEvent = { kind: 'terminal', callId: 'call-2', state: 'rejected' };
  const online: Wire2P2pCallEvent = { kind: 'terminal', callId: 'call-3', state: 'ended' };
  let deliverOnline!: (value: Wire2P2pCallEvent) => void;
  let endRead!: (reason: Error) => void;
  const events = {
    recv: vi.fn(() => new Promise<Wire2P2pCallEvent>((resolve, reject) => {
      deliverOnline = resolve; endRead = reject;
    })),
    close: vi.fn(() => endRead(new Error('closed'))),
    free: vi.fn(),
  };
  const endpoint = () => ({ endpointId: crypto.randomUUID(), expiresAt: String(Date.now() + 60_000),
    unregister: vi.fn(async () => true), free: vi.fn() });
  const first = endpoint();
  const second = { ...endpoint(), expiresAt: String(Date.now() + 105_000) };
  const register = vi.fn().mockResolvedValueOnce(first).mockResolvedValueOnce(second);
  const acknowledge = vi.fn(async (ids: readonly string[]) => ({ deletedItemIds: [...ids], missingItemIds: [] }));
  const readCallEvent = vi.fn(async (id: string) => id === 'processed' ? terminal : id === 'pending' ? unrelated : null);
  const batch = {
    items: ['processed', 'pending', 'other'].map((itemId) => ({ itemId })),
    acknowledge, readCallEvent, free: vi.fn(),
  } as unknown as Wire2P2pMailboxBatch;
  const pull = vi.fn(async () => batch);
  const onEvent = vi.fn(async (event: Wire2P2pCallEvent, signal: AbortSignal) => !signal.aborted && event.callId !== 'call-2');
  const onError = vi.fn();
  const link = new BrowserCallLink({ subscribe: async () => events, register, pull, onEvent, onError });

  await link.start();
  expect(events.recv).toHaveBeenCalled();
  expect(onEvent.mock.calls.map(([event]) => event)).toEqual([terminal, unrelated]);
  expect(acknowledge).toHaveBeenCalledWith(['processed']);
  expect(batch.free).toHaveBeenCalledOnce();
  deliverOnline(online);
  await vi.advanceTimersByTimeAsync(0);
  expect(onEvent).toHaveBeenCalledWith(online, expect.any(AbortSignal));
  await vi.advanceTimersByTimeAsync(45_000);
  expect(register).toHaveBeenCalledTimes(2);
  expect(first.free).toHaveBeenCalledOnce();
  expect(first.unregister).not.toHaveBeenCalled();
  await link.close();
  expect(events.close).toHaveBeenCalledOnce();
  expect(events.free).toHaveBeenCalledOnce();
  expect(second.unregister).toHaveBeenCalledOnce();
  expect(second.free).toHaveBeenCalledOnce();
  expect(onEvent.mock.calls[0][1].aborted).toBe(true);
  expect(onError).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(120_000);
  expect(register).toHaveBeenCalledTimes(2);
});

it('should withdraw a registration returned after close without starting the mailbox', async () => {
  let finishRegister!: (endpoint: { endpointId: string; expiresAt: string; unregister(): Promise<boolean>; free(): void }) => void;
  const register = vi.fn(() => new Promise<Parameters<typeof finishRegister>[0]>((resolve) => { finishRegister = resolve; }));
  let endRead!: (reason: Error) => void;
  const events = {
    recv: vi.fn(() => new Promise<Wire2P2pCallEvent>((_, reject) => { endRead = reject; })),
    close: vi.fn(() => endRead(new Error('closed'))), free: vi.fn(),
  };
  const endpoint = { endpointId: 'late', expiresAt: String(Date.now() + 60_000), unregister: vi.fn(async () => true), free: vi.fn() };
  const pull = vi.fn();
  const onEvent = vi.fn();
  const onError = vi.fn();
  const link = new BrowserCallLink({ subscribe: async () => events, register, pull, onEvent, onError });
  const opening = link.start();
  await vi.waitFor(() => expect(register).toHaveBeenCalledOnce());
  await link.close();
  finishRegister(endpoint);
  await opening;
  expect(endpoint.unregister).toHaveBeenCalledOnce();
  expect(endpoint.free).toHaveBeenCalledOnce();
  expect(events.free).toHaveBeenCalledOnce();
  expect(pull).not.toHaveBeenCalled();
  expect(onEvent).not.toHaveBeenCalled();
  expect(onError).not.toHaveBeenCalled();
});

it('should free a retired endpoint when its unregister receipt never arrives', async () => {
  vi.useFakeTimers();
  let rejectUnregister!: (reason: Error) => void;
  const unconfirmed = new Promise<boolean>((_resolve, reject) => { rejectUnregister = reject; });
  const endpoint = { endpointId: 'retired', expiresAt: String(Date.now() + 60_000),
    unregister: vi.fn(() => unconfirmed), free: vi.fn() };
  const events = { recv: () => new Promise<Wire2P2pCallEvent>(() => {}), close: vi.fn(), free: vi.fn() };
  const batch = { items: [], readCallEvent: vi.fn(), acknowledge: vi.fn(), free: vi.fn() };
  const onError = vi.fn();
  const link = new BrowserCallLink({ subscribe: async () => events, register: async () => endpoint,
    pull: async () => batch, onEvent: vi.fn(), onError });
  await link.start();
  const finished = vi.fn();
  const closing = link.close().then(finished);
  try {
    await vi.advanceTimersByTimeAsync(4999);
    expect(endpoint.unregister).toHaveBeenCalledOnce();
    expect(events.free).toHaveBeenCalledOnce();
    expect(endpoint.free).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(endpoint.free).toHaveBeenCalledOnce();
    expect(finished).toHaveBeenCalledOnce();
  } finally {
    rejectUnregister(new Error('retired link disconnected'));
    await closing;
  }
  expect(endpoint.free).toHaveBeenCalledOnce();
  expect(onError).not.toHaveBeenCalled();
});

it('should reopen the online stream and renew the endpoint while a mailbox request is still pending', async () => {
  vi.useFakeTimers();
  const stream = () => {
    let complete!: (event: Wire2P2pCallEvent) => void;
    let disconnect!: (error: Error) => void;
    return {
      recv: vi.fn(() => new Promise<Wire2P2pCallEvent>((resolve, reject) => {
        complete = resolve;
        disconnect = reject;
      })),
      close: vi.fn(() => disconnect(new Error('retired'))),
      free: vi.fn(),
      deliver: (event: Wire2P2pCallEvent) => complete(event),
      disconnect: () => disconnect(new Error('connection dropped')),
    };
  };
  const firstStream = stream();
  const secondStream = stream();
  const subscribe = vi.fn().mockResolvedValueOnce(firstStream).mockResolvedValueOnce(secondStream);
  const endpoint = (endpointId: string, expiresAt: number) => ({
    endpointId, expiresAt: String(expiresAt), unregister: vi.fn(async () => true), free: vi.fn(),
  });
  const firstEndpoint = endpoint('original', Date.now() + 60_000);
  const secondEndpoint = endpoint('renewed', Date.now() + 105_000);
  const register = vi.fn().mockResolvedValueOnce(firstEndpoint).mockResolvedValueOnce(secondEndpoint);
  let finishPull!: (batch: Wire2P2pMailboxBatch) => void;
  const pull = vi.fn(() => new Promise<Wire2P2pMailboxBatch>((resolve) => { finishPull = resolve; }));
  const batch: Wire2P2pMailboxBatch = {
    items: [], acknowledge: vi.fn(), readCallEvent: vi.fn(), free: vi.fn(),
  };
  const online: Wire2P2pCallEvent = { kind: 'terminal', callId: 'recovered-link', state: 'ended' };
  const onEvent = vi.fn(async () => true);
  const link = new BrowserCallLink({ subscribe, register, pull, onEvent, onError: vi.fn() });
  const started = link.start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(pull).toHaveBeenCalledOnce();
    firstStream.disconnect();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(subscribe).toHaveBeenCalledTimes(2);
    secondStream.deliver(online);
    await vi.advanceTimersByTimeAsync(40_000);
    expect(register).toHaveBeenCalledTimes(2);
    expect(firstEndpoint.free).toHaveBeenCalledOnce();
    expect(onEvent).toHaveBeenCalledExactlyOnceWith(online, expect.any(AbortSignal));
    expect(pull).toHaveBeenCalledOnce();
  } finally {
    await link.close();
    finishPull(batch);
    await started;
  }
  expect(firstStream.free).toHaveBeenCalledOnce();
  expect(secondStream.free).toHaveBeenCalledOnce();
  expect(secondEndpoint.unregister).toHaveBeenCalledOnce();
  expect(batch.acknowledge).not.toHaveBeenCalled();
  expect(batch.free).toHaveBeenCalledOnce();
});

it.each(['online', 'mailbox'])('should prioritize a terminal from %s while keeping ordinary signals in order', async (source) => {
  const signals: Wire2P2pCallEvent[] = [1, 2].map((sequence) => ({
    kind: 'signal', signalType: 'ice', callId: 'active-call', appId: '7',
    senderAccountId: '10', senderDeviceId: '11', targetAccountId: '8', targetDeviceId: '9',
    encryptedSignal: new Uint8Array([sequence]), createdAt: '1800000000000',
  }));
  const terminal: Wire2P2pCallEvent = { kind: 'terminal', callId: 'active-call', state: 'ended' };
  const queuedEvents = source === 'online' ? [...signals, terminal] : [];
  const offline = new Map(source === 'mailbox' ? [['first', signals[0]], ['second', signals[1]], ['terminal', terminal]] : []);
  const acknowledge = vi.fn(async (ids: readonly string[]) => ({ deletedItemIds: [...ids], missingItemIds: [] }));
  const batch = {
    items: [...offline.keys()].map((itemId) => ({ itemId })),
    readCallEvent: async (itemId: string) => offline.get(itemId) ?? null,
    acknowledge,
    free: vi.fn(),
  } as unknown as Wire2P2pMailboxBatch;
  let closeStream: ((error: Error) => void) | undefined;
  const recv = vi.fn(async (): Promise<Wire2P2pCallEvent> => queuedEvents.shift()
    ?? await new Promise((_, reject) => { closeStream = reject; }));
  let finishFirst!: () => void;
  const firstHandling = new Promise<void>((resolve) => { finishFirst = resolve; });
  const onEvent = vi.fn(async (event: Wire2P2pCallEvent) => {
    if (event === signals[0]) await firstHandling;
    return event !== signals[0];
  });
  const link = new BrowserCallLink({
    subscribe: async () => ({ recv, close: () => closeStream?.(new Error('closed')), free() {} }),
    register: async () => ({ endpointId: 'endpoint', expiresAt: String(Date.now() + 60_000), unregister: async () => true, free() {} }),
    pull: async () => batch,
    onEvent,
    onError: vi.fn(),
  });
  const started = link.start();
  try {
    await vi.waitFor(() => expect(onEvent.mock.calls.map(([event]) => event)).toEqual([signals[0], terminal]), { timeout: 300 });
    expect(acknowledge).not.toHaveBeenCalled();
    finishFirst();
    await vi.waitFor(() => expect(onEvent.mock.calls.map(([event]) => event)).toEqual([signals[0], terminal, signals[1]]));
    await started;
    if (source === 'mailbox') expect(acknowledge).toHaveBeenCalledExactlyOnceWith(['second', 'terminal']);
    expect(batch.free).toHaveBeenCalledOnce();
  } finally { finishFirst(); await link.close(); await started; }
});

it('should bound the online read-ahead and resume without dropping signals', async () => {
  const signals: Wire2P2pCallEvent[] = Array.from({ length: 36 }, (_, sequence) => ({
    kind: 'signal', signalType: 'ice', callId: 'active-call', appId: '7',
    senderAccountId: '10', senderDeviceId: '11', targetAccountId: '8', targetDeviceId: '9',
    encryptedSignal: new Uint8Array([sequence]), createdAt: '1800000000000',
  }));
  let readIndex = 0;
  let closeStream: ((error: Error) => void) | undefined;
  const recv = vi.fn(async (): Promise<Wire2P2pCallEvent> => signals[readIndex++]
    ?? await new Promise((_, reject) => { closeStream = reject; }));
  let finishFirst!: () => void;
  const firstHandling = new Promise<void>((resolve) => { finishFirst = resolve; });
  const onEvent = vi.fn(async (event: Wire2P2pCallEvent) => {
    if (event === signals[0]) await firstHandling;
    return true;
  });
  const link = new BrowserCallLink({
    subscribe: async () => ({ recv, close: () => closeStream?.(new Error('closed')), free() {} }),
    register: async () => ({ endpointId: 'endpoint', expiresAt: String(Date.now() + 60_000), unregister: async () => true, free() {} }),
    pull: async () => ({ items: [], readCallEvent: vi.fn(), acknowledge: vi.fn(), free() {} }),
    onEvent,
    onError: vi.fn(),
  });
  try {
    await link.start();
    await vi.waitFor(() => expect(recv).toHaveBeenCalledTimes(33));
    expect(onEvent).toHaveBeenCalledOnce();
    finishFirst();
    await vi.waitFor(() => expect(onEvent.mock.calls.map(([event]) => event)).toEqual(signals));
    expect(recv).toHaveBeenCalledTimes(37);
  } finally { finishFirst(); await link.close(); }
});

it('should leave a pending mailbox item unconfirmed when its event handler is retired', async () => {
  let finishDelivery!: (handled: boolean) => void;
  let deliverySignal!: AbortSignal;
  const onEvent = vi.fn((_: Wire2P2pCallEvent, signal: AbortSignal) => {
    deliverySignal = signal;
    return new Promise<boolean>((resolve) => { finishDelivery = resolve; });
  });
  const batch = {
    items: [{ itemId: 'offer' }],
    readCallEvent: async () => ({ kind: 'terminal', callId: 'call-1', state: 'ended' }),
    acknowledge: vi.fn(), free: vi.fn(),
  } as unknown as Wire2P2pMailboxBatch;
  let stopRead!: (error: Error) => void;
  const link = new BrowserCallLink({
    subscribe: async () => ({
      recv: () => new Promise((_, reject) => { stopRead = reject; }),
      close: () => stopRead(new Error('closed')),
      free() {},
    }),
    register: async () => ({ endpointId: 'endpoint', expiresAt: String(Date.now() + 60_000), unregister: async () => true, free() {} }),
    pull: async () => batch, onEvent, onError: vi.fn(),
  });
  const start = link.start();
  await vi.waitFor(() => expect(onEvent).toHaveBeenCalledOnce());
  await link.close();
  expect(deliverySignal.aborted).toBe(true);
  finishDelivery(true);
  await start;
  expect(batch.acknowledge).not.toHaveBeenCalled();
  expect(batch.free).toHaveBeenCalledOnce();
});
