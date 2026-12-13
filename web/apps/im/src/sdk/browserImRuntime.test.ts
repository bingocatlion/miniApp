import { afterEach, expect, it, vi } from 'vitest';
import type { Wire2AttachmentMultipartOptions } from '../../../../../sdk/bindings-wasm/types/wire2-outbox';
import type { AuthenticatedDeviceSession } from '../auth/identityHost';
import type { MessageAttachment } from '../chat/contracts';
import { ImSessionService } from '../session/ImSessionService';
import type { ConfirmedImScope } from '../session/scope';
import type { LoadBrowserCallDeviceKey } from './browserCallDeviceKey';
import type { BrowserCallCipherFactory } from './browserRelayCall';
import { createBrowserImRuntime } from './browserImRuntime';

const boundary = vi.hoisted(() => ({
  scope: { appId: '7', userId: '9007199254740993', deviceRef: 'dev_9007199254740995' },
  supportsCalls: true,
  supportsKeyDirectory: false,
  supportsAttachmentRange: false,
  supportsAttachmentUpload: false,
  connectionCount: 0,
  retiredConnection: undefined as number | undefined,
  publishCallKey: vi.fn(),
  getCallKey: vi.fn(),
  disconnect: vi.fn(async () => {}),
  listCallDevices: vi.fn(async () => []),
  registerCallEndpoint: vi.fn(),
  subscribeCalls: vi.fn(),
  pullCallMailbox: vi.fn(),
  queueText: vi.fn(async () => {}),
  downloadRange: vi.fn(),
  uploadAttachment: vi.fn(),
  abortMultipart: vi.fn(),
}));

vi.mock('../../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js', () => ({
  default: async () => {},
  ImEncryption: { Plain: 0 },
  AuthManager: class { free() {} },
  MessagingClient: class {
    connection = ++boundary.connectionCount;
    configureProtocolRuntimeFromPlatform = vi.fn(async () => {});
    getConfirmedImScope = async () => this.connection === boundary.retiredConnection ? null : boundary.scope;
    set_update_listener = vi.fn();
    free = vi.fn();
    disconnect = boundary.disconnect;
    registerWire2RelayCallEndpoint = boundary.registerCallEndpoint;
    subscribeWire2P2pCalls = boundary.subscribeCalls;
    pullWire2P2pMailbox = boundary.pullCallMailbox;
    openWire2P2pCall = vi.fn();
    listWire2CallDevices = boundary.listCallDevices;
    queueWire2Text = boundary.queueText;
    downloadWire2AttachmentRange = boundary.supportsAttachmentRange ? boundary.downloadRange : undefined;
    uploadWire2Attachment = boundary.supportsAttachmentUpload ? boundary.uploadAttachment : undefined;
    queueWire2Attachment = boundary.supportsAttachmentUpload ? vi.fn() : undefined;
    abortWire2MultipartAttachment = boundary.supportsAttachmentUpload ? boundary.abortMultipart : undefined;
    getWire2TurnGrant = boundary.supportsCalls ? vi.fn() : undefined;
    publishWire2CallDeviceKey = boundary.supportsKeyDirectory ? boundary.publishCallKey : undefined;
    getWire2CallDeviceKey = boundary.supportsKeyDirectory ? boundary.getCallKey : undefined;
  },
}));

const session: AuthenticatedDeviceSession = {
  deviceId: 'browser-input-id', deviceKeyRef: 'mp_dk_fixture', deviceSession: 'mpdv_fixture',
  userRef: 'mp_usr_fixture', expiresIn: 90,
  signer: { publicKey: new Uint8Array(32), sign: vi.fn(async () => new Uint8Array(64)) },
  noisePrivateKey: new Uint8Array(32),
};
const mediaAttachment: MessageAttachment = {
  kind: 'audio', fileId: '7f68b841-9d19-4773-8dd3-d2117967f4e9', fileName: '消息.wav',
  mimeType: 'audio/wav', sizeBytes: '262145',
};
const mediaInterval = { start: '262142', end: '262144' };

/** Provides only the existing Auth contract fields used by this runtime. */
function authHost(userRef = session.userRef, attachmentUploadOrigin?: string) {
  const fetch = vi.fn(async (path: string) => {
    if (path === '/api/im-auth/config') return Response.json({ wireAppRef: 'mp_app_fixture', attachmentUploadOrigin });
    expect(path).toBe('/api/im-auth/sessions/inspect');
    return Response.json({ userRef, deviceKeyRef: session.deviceKeyRef, expiresAt: '2027-01-02T00:00:00Z' });
  });
  vi.stubGlobal('fetch', fetch);
  return fetch;
}

afterEach(() => {
  boundary.supportsCalls = true;
  boundary.supportsKeyDirectory = false;
  boundary.supportsAttachmentRange = false;
  boundary.supportsAttachmentUpload = false;
  boundary.downloadRange.mockReset();
  boundary.registerCallEndpoint.mockReset();
  boundary.subscribeCalls.mockReset();
  boundary.pullCallMailbox.mockReset();
  boundary.uploadAttachment.mockReset();
  boundary.abortMultipart.mockReset();
  boundary.retiredConnection = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

it('should time out a stalled public configuration body and allow the same IM session to retry', async () => {
  vi.useFakeTimers();
  let configReads = 0;
  const request = vi.fn(async (path: string, options?: RequestInit) => {
    if (path === '/api/im-auth/config') {
      if (++configReads === 1) return {
        ok: true,
        status: 200,
        json: () => new Promise((_, reject) => {
          options?.signal?.addEventListener('abort', () => reject(options.signal?.reason), { once: true });
        }),
      };
      return Response.json({ wireAppRef: 'mp_app_fixture' });
    }
    expect(path).toBe('/api/im-auth/sessions/inspect');
    return Response.json({ userRef: session.userRef, deviceKeyRef: session.deviceKeyRef, expiresAt: '2099-01-01T00:00:00Z' });
  });
  vi.stubGlobal('fetch', request);
  const connections = boundary.connectionCount;
  const service = new ImSessionService(createBrowserImRuntime);
  const opening = service.connect(session);

  await vi.advanceTimersByTimeAsync(10_000);
  expect(service.getSnapshot()).toEqual({ phase: 'failed', message: 'IM 连接失败，请重试。' });
  await opening;
  expect(request.mock.calls[0][1]?.signal?.aborted).toBe(true);
  expect(boundary.connectionCount).toBe(connections);
  expect(service.getRuntime()).toBeNull();

  await service.connect(session);
  expect(service.getSnapshot()).toEqual({ phase: 'ready', scope: boundary.scope });
  expect(boundary.connectionCount).toBe(connections + 1);
  expect(request.mock.calls.map(([path]) => path)).toEqual([
    '/api/im-auth/config', '/api/im-auth/config', '/api/im-auth/sessions/inspect',
  ]);
  await service.close();
});

it('should read public configuration and device authority from the same configured host prefix', async () => {
  vi.stubEnv('VITE_IM_AUTH_HOST_PATH', '/embedded/im-auth/');
  const request = vi.fn(async (path: string) => path.endsWith('/config')
    ? Response.json({ wireAppRef: 'mp_app_fixture' })
    : Response.json({ userRef: session.userRef, deviceKeyRef: session.deviceKeyRef, expiresAt: '2099-01-01T00:00:00Z' }));
  vi.stubGlobal('fetch', request);
  const runtime = await createBrowserImRuntime(session);
  try {
    await expect(runtime.checkAuthorization?.()).resolves.toBe(true);
    expect(request.mock.calls.map(([path]) => path)).toEqual([
      '/embedded/im-auth/config', '/embedded/im-auth/sessions/inspect',
    ]);
  } finally {
    await runtime.close();
  }
});

it('should abort a staged multipart upload before a cancelled retry finishes reading its file', async () => {
  authHost(session.userRef, 'https://storage.example.test');
  boundary.supportsAttachmentUpload = true;
  const runtime = await createBrowserImRuntime(session);
  const uploads = runtime.privateMessaging!.attachmentUploads!;
  const conversation = 'fixture-conversation';
  const uploadId = 'f050eea3-10d3-4b0a-8ccc-5627d9167b0f';
  const checkpoint = { fileId: 'staged-file', uploadId: 'staged-multipart', etags: ['accepted-part'] };
  const bytes = new ArrayBuffer(5 * 1024 * 1024 + 1);
  const file = new File([bytes], 'multipart.bin');
  let finishRead!: (buffer: ArrayBuffer) => void;
  const delayedRead = new Promise<ArrayBuffer>((resolve) => { finishRead = resolve; });
  const read = vi.fn().mockResolvedValueOnce(bytes).mockReturnValueOnce(delayedRead);
  Object.defineProperty(file, 'arrayBuffer', { value: read });
  boundary.uploadAttachment.mockImplementationOnce((...args: unknown[]) => {
    const multipart = args[12] as Wire2AttachmentMultipartOptions;
    multipart.onCheckpoint(checkpoint);
    return Promise.reject(new Error('upload interrupted'));
  });

  const retry = new AbortController();
  try {
    await expect(uploads.upload(conversation, uploadId, file, new AbortController().signal, vi.fn()))
      .rejects.toThrow('upload interrupted');

    const pending = uploads.upload(conversation, uploadId, file, retry.signal, vi.fn());
    const cancelled = expect(pending).rejects.toMatchObject({ name: 'AbortError' });
    expect(read).toHaveBeenCalledTimes(2);
    retry.abort();
    try {
      expect(boundary.abortMultipart).toHaveBeenCalledExactlyOnceWith(
        location.origin, 'mp_app_fixture', session.deviceSession, session.noisePrivateKey, expect.any(Function),
        checkpoint.fileId, checkpoint.uploadId,
      );
    } finally {
      finishRead(bytes);
      await cancelled;
    }
    expect(boundary.uploadAttachment).toHaveBeenCalledOnce();
    await uploads.cancel!(conversation, uploadId);
    expect(boundary.abortMultipart).toHaveBeenCalledOnce();
  } finally {
    await runtime.close();
  }
});

it('should request only the exact media byte interval and discard a range returned after the browser link closes', async () => {
  authHost();
  boundary.supportsAttachmentRange = true;
  const runtime = await createBrowserImRuntime(session);
  const attachment = mediaAttachment;
  const range = mediaInterval;
  const signal = new AbortController().signal;
  try {
    const read = runtime.privateMessaging?.readAttachmentRange;
    expect(read).toBeTypeOf('function');
    const bytes = new Uint8Array([1, 2, 3]);
    boundary.downloadRange.mockResolvedValueOnce(bytes);
    await expect(read!(attachment, range, signal)).resolves.toEqual(bytes);
    expect(boundary.downloadRange).toHaveBeenCalledExactlyOnceWith(
      location.origin, 'mp_app_fixture', session.deviceSession, session.noisePrivateKey, expect.any(Function),
      attachment.fileId, attachment.sizeBytes, attachment.mimeType, range.start, range.end, signal,
    );

    const cancelled = new AbortController();
    cancelled.abort();
    await expect(read!(attachment, range, cancelled.signal)).rejects.toMatchObject({ name: 'AbortError' });
    expect(boundary.downloadRange).toHaveBeenCalledOnce();

    let finish!: (bytes: Uint8Array) => void;
    boundary.downloadRange.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const pending = read!(attachment, range, signal);
    await runtime.close();
    finish(bytes);
    await expect(pending).rejects.toThrow('IM attachment link retired');
  } finally {
    await runtime.close();
  }
});

it('should discard an attachment range from a replaced link and use the confirmed replacement for the next seek', async () => {
  vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'performance'] });
  authHost();
  boundary.supportsAttachmentRange = true;
  let finish!: (bytes: Uint8Array) => void;
  boundary.downloadRange.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
  const runtime = await createBrowserImRuntime(session);
  const initialConnection = boundary.connectionCount;
  const connectivity = vi.fn();
  const stop = runtime.subscribeConnectivity!(boundary.scope, connectivity);
  try {
    const read = runtime.privateMessaging!.readAttachmentRange!;
    const signal = new AbortController().signal;
    const previousBytes = read(mediaAttachment, mediaInterval, signal);
    expect(finish).toBeTypeOf('function');
    boundary.retiredConnection = initialConnection;
    await vi.advanceTimersByTimeAsync(2000);
    expect(connectivity.mock.calls).toEqual([[false], [true]]);
    expect(boundary.connectionCount).toBe(initialConnection + 1);
    finish(new Uint8Array([1, 2, 3]));
    await expect(previousBytes).rejects.toThrow('IM attachment link retired');
    const newBytes = new Uint8Array([4, 5, 6]);
    boundary.downloadRange.mockResolvedValueOnce(newBytes);
    await expect(read(mediaAttachment, mediaInterval, signal)).resolves.toEqual(newBytes);
  } finally {
    stop();
    await runtime.close();
  }
});

it('should create a host call cipher for the verified IM device and end its lifetime when the account closes', async () => {
  const fetch = authHost();
  const factory = vi.fn((_scope: ConfirmedImScope, signal: AbortSignal, _loadDeviceKey: LoadBrowserCallDeviceKey) => {
    expect(signal.aborted).toBe(false);
    return { seal: vi.fn(), open: vi.fn() };
  });

  const runtime = await createBrowserImRuntime(session, factory);

  try {
    expect(fetch).toHaveBeenCalledWith('/api/im-auth/sessions/inspect', expect.anything());
    expect(factory).toHaveBeenCalledExactlyOnceWith(boundary.scope, expect.any(AbortSignal), expect.any(Function), undefined);
    await expect(runtime.calls?.listDevices('9007199254740994')).resolves.toEqual([]);
  } finally {
    await runtime.close();
  }
  expect(factory.mock.calls[0][1].aborted).toBe(true);
  await expect(factory.mock.calls[0][2]()).rejects.toMatchObject({ name: 'AbortError' });
  expect(boundary.disconnect).toHaveBeenCalledOnce();
});

it('should resume authenticated IM while the retired call endpoint still waits to unregister', async () => {
  vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'performance'] });
  authHost();
  let finishUnregister!: (removed: boolean) => void;
  const pending = new Promise<boolean>((resolve) => { finishUnregister = resolve; });
  const endpoint = (endpointId: string, unregister: () => Promise<boolean>) => ({
    endpointId, expiresAt: String(Date.now() + 60_000), unregister: vi.fn(unregister), free: vi.fn(),
  });
  const retired = endpoint('retired', () => pending);
  const current = endpoint('current', async () => true);
  boundary.registerCallEndpoint.mockResolvedValueOnce(retired).mockResolvedValueOnce(current);
  boundary.subscribeCalls.mockImplementation(async () => ({ recv: () => new Promise(() => {}), close: vi.fn(), free: vi.fn() }));
  boundary.pullCallMailbox.mockImplementation(async () => ({ items: [], readCallEvent: vi.fn(), acknowledge: vi.fn(), free: vi.fn() }));
  boundary.disconnect.mockClear();
  const runtime = await createBrowserImRuntime(session, { seal: vi.fn(), open: vi.fn() });
  const original = boundary.connectionCount;
  runtime.calls!.listen({ onEvent: vi.fn(async () => true), onError: vi.fn() });
  const connectivity = vi.fn();
  const stop = runtime.subscribeConnectivity!(boundary.scope, connectivity);
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(boundary.registerCallEndpoint).toHaveBeenCalledOnce();
    boundary.retiredConnection = original;
    await vi.advanceTimersByTimeAsync(2000);
    expect(retired.unregister).toHaveBeenCalledOnce();
    expect(retired.free).not.toHaveBeenCalled();
    expect(boundary.registerCallEndpoint).toHaveBeenCalledTimes(2);
    expect(connectivity.mock.calls).toEqual([[false], [true]]);

    const closed = vi.fn();
    const closing = runtime.close().then(closed);
    await vi.advanceTimersByTimeAsync(0);
    expect(current.free).toHaveBeenCalledOnce();
    expect(closed).not.toHaveBeenCalled();
    expect(boundary.disconnect).toHaveBeenCalledOnce();
    finishUnregister(true);
    await closing;
    expect(retired.free).toHaveBeenCalledOnce();
  } finally {
    finishUnregister(true);
    stop();
    await runtime.close();
  }
  expect(current.free).toHaveBeenCalledOnce();
  expect(boundary.disconnect).toHaveBeenCalledTimes(2);
});

it('should scope the call key directory to the authenticated host and discard a response after logout', async () => {
  authHost();
  boundary.supportsKeyDirectory = true;
  let finishLookup!: (result: null) => void;
  boundary.getCallKey.mockImplementationOnce(() => new Promise((resolve) => { finishLookup = resolve; }));
  const factory = vi.fn<BrowserCallCipherFactory>(() => ({ seal: vi.fn(), open: vi.fn() }));
  const runtime = await createBrowserImRuntime(session, factory);

  try {
    const directory = factory.mock.calls[0][3]!;
    expect(directory).toBeDefined();
    const proof = {
      owner: { ...boundary.scope, deviceKeyRef: session.deviceKeyRef },
      revision: '1', expiresAt: '1893456000', publicKey: new Uint8Array(32), signature: new Uint8Array(64),
    };
    await expect(directory.publish({ ...proof, owner: { ...proof.owner, userId: '42' } })).rejects.toThrow();
    expect(boundary.publishCallKey).not.toHaveBeenCalled();
    boundary.publishCallKey.mockResolvedValueOnce({ revision: '1', replayed: false });
    await expect(directory.publish(proof)).resolves.toEqual({ revision: '1', replayed: false });
    expect(boundary.publishCallKey).toHaveBeenCalledWith(location.origin, session.deviceSession, undefined, session.noisePrivateKey,
      { deviceKeyRef: session.deviceKeyRef, revision: '1', expiresAt: '1893456000', publicKey: proof.publicKey,
        signature: proof.signature }, expect.any(Function));
    const pendingLookup = directory.get('9007199254740994', '9007199254740996', '9007199254740997');
    await vi.waitFor(() => expect(boundary.getCallKey).toHaveBeenCalledWith(
      '9007199254740994', '9007199254740996', '9007199254740997'));
    await runtime.close();
    finishLookup(null);
    await expect(pendingLookup).rejects.toMatchObject({ name: 'AbortError' });
  } finally {
    await runtime.close();
  }
});

it('should discard a call key lookup on the retired link and allow a new lookup after same-device recovery', async () => {
  vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'performance'] });
  authHost();
  boundary.supportsKeyDirectory = true;
  let completeLookup!: (result: null) => void;
  boundary.getCallKey.mockImplementationOnce(() => new Promise((resolve) => { completeLookup = resolve; }));
  const factory = vi.fn<BrowserCallCipherFactory>(() => ({ seal: vi.fn(), open: vi.fn() }));
  const runtime = await createBrowserImRuntime(session, factory);
  const initialConnection = boundary.connectionCount;
  const connectivity = vi.fn();
  const stop = runtime.subscribeConnectivity!(boundary.scope, connectivity);
  try {
    const directory = factory.mock.calls[0][3]!;
    const peer = ['9007199254740994', '9007199254740996'] as const;
    const pendingLookup = directory.get(...peer);
    await vi.waitFor(() => expect(completeLookup).toBeTypeOf('function'));
    boundary.retiredConnection = initialConnection;
    await vi.advanceTimersByTimeAsync(2000);
    expect(connectivity.mock.calls).toEqual([[false], [true]]);
    expect(boundary.connectionCount).toBe(initialConnection + 1);
    completeLookup(null);
    await expect(pendingLookup).rejects.toThrow('The call key connection changed');
    boundary.getCallKey.mockResolvedValueOnce(null);
    await expect(directory.get(...peer)).resolves.toBeNull();
  } finally {
    stop();
    await runtime.close();
  }
});

it('should keep call encryption closed when Auth no longer binds the session to its original account', async () => {
  authHost('mp_usr_another_account');
  const factory = vi.fn(() => ({ seal: vi.fn(), open: vi.fn() }));

  const runtime = await createBrowserImRuntime(session, factory);

  try {
    expect(factory).not.toHaveBeenCalled();
    expect(runtime.calls).toBeUndefined();
    await expect(runtime.checkAuthorization?.()).resolves.toBe(false);
  } finally {
    await runtime.close();
  }
});

it('should leave private messaging available if the host cipher cannot be created', async () => {
  authHost();
  const factory = vi.fn((_scope: ConfirmedImScope, _lifetime: AbortSignal) => {
    throw new Error('Unavailable host key');
  });

  const runtime = await createBrowserImRuntime(session, factory);

  try {
    expect(factory).toHaveBeenCalledOnce();
    expect(factory.mock.calls[0][1].aborted).toBe(true);
    expect(runtime.calls).toBeUndefined();
    const messaging = runtime.privateMessaging!;
    const messageId = messaging.createClientMessageId();
    await messaging.queueText('dm:41:42', messageId, '仍可提交文字');
    expect(boundary.queueText).toHaveBeenCalledExactlyOnceWith('dm:41:42', messageId, '仍可提交文字');
    await expect(runtime.checkAuthorization?.()).resolves.toBe(true);
  } finally {
    await runtime.close();
  }
});

it('should skip host encryption setup when the active SDK lacks a call function', async () => {
  const fetch = authHost();
  boundary.supportsCalls = false;
  const factory = vi.fn(() => ({ seal: vi.fn(), open: vi.fn() }));

  const runtime = await createBrowserImRuntime(session, factory);

  try {
    expect(factory).not.toHaveBeenCalled();
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(runtime.calls).toBeUndefined();
    expect(runtime.privateMessaging).toBeDefined();
    expect(runtime.privateMessaging?.readAttachmentRange).toBeUndefined();
  } finally {
    await runtime.close();
  }
});

it('should deny a prebuilt host cipher when Auth no longer binds the original device', async () => {
  authHost('mp_usr_another_account');
  const cipher = { seal: vi.fn(), open: vi.fn() };

  const runtime = await createBrowserImRuntime(session, cipher);

  try {
    expect(runtime.calls).toBeUndefined();
    expect(cipher.open).not.toHaveBeenCalled();
    await expect(runtime.checkAuthorization?.()).resolves.toBe(false);
  } finally {
    await runtime.close();
  }
});

it('should keep the existing host cipher instance entry point usable', async () => {
  const fetch = authHost();
  const cipher = { seal: vi.fn(), open: vi.fn() };

  const runtime = await createBrowserImRuntime(session, cipher);

  try {
    await expect(runtime.calls?.listDevices('9007199254740994')).resolves.toEqual([]);
    expect(fetch.mock.calls.map(([path]) => path)).toEqual(['/api/im-auth/config', '/api/im-auth/sessions/inspect']);
  } finally {
    await runtime.close();
  }
});

it('should allow the normal chat login gate after an unavailable call-specific Auth check', async () => {
  const fetch = authHost();
  fetch.mockImplementationOnce(fetch.getMockImplementation()!)
    .mockImplementationOnce(async (path) => {
      expect(path).toBe('/api/im-auth/sessions/inspect');
      return Response.json({ error: 'Auth temporarily unavailable' }, { status: 503 });
    });
  const factory = vi.fn(() => ({ seal: vi.fn(), open: vi.fn() }));
  const service = new ImSessionService((identity) => createBrowserImRuntime(identity, factory));

  try {
    await service.connect(session);
    expect(service.getSnapshot()).toEqual({ phase: 'ready', scope: boundary.scope });
    expect(factory).not.toHaveBeenCalled();
    const runtime = service.getRuntime()!;
    expect(runtime.calls).toBeUndefined();
    const messaging = runtime.privateMessaging!;
    const messageId = messaging.createClientMessageId();
    await messaging.queueText('dm:41:42', messageId, '检查恢复后的消息');
    expect(boundary.queueText).toHaveBeenCalledWith('dm:41:42', messageId, '检查恢复后的消息');
  } finally {
    await service.close();
  }
});
