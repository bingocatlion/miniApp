import { afterEach, expect, it, vi } from 'vitest';
import type { Wire2P2pCall } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call';
import type { Wire2P2pOnlineSignal } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call-events';
import { BrowserRelayCall, type BrowserCallCipher } from './browserRelayCall';

afterEach(() => vi.unstubAllGlobals());

it('should keep local ICE behind the encrypted offer receipt and apply only the selected device answer', async () => {
  const candidate = 'candidate:1 1 udp 123 192.0.2.1 5000 typ relay';
  const local = { appId: '7', accountId: '9007199254740993', deviceId: '9007199254740995' };
  const remote = { appId: '7', accountId: '9007199254740994', deviceId: '9007199254740996' };
  const directoryDevice = { ...remote, deviceName: '另一个设备', relayOnly: true };
  const listeners = new Map<string, (event: unknown) => void>();
  const peer = {
    addEventListener: (name: string, listener: (event: unknown) => void) => listeners.set(name, listener),
    close: vi.fn(), addTrack: vi.fn(), getSenders: () => [],
    setRemoteDescription: vi.fn(async () => {}), setLocalDescription: vi.fn(async () => {
      listeners.get('icecandidate')?.({ candidate: { candidate, toJSON: () => ({ candidate, sdpMid: '0' }) } });
    }),
    createOffer: async () => ({ type: 'offer', sdp: 'local-sdp' }),
  };
  vi.stubGlobal('RTCPeerConnection', class { constructor() { return peer; } });
  const track = { stop: vi.fn() };
  let releaseOffer!: (value: 'relay') => void;
  const receipt = new Promise<'relay'>((resolve) => { releaseOffer = resolve; });
  const wire: Wire2P2pCall = {
    invite: vi.fn(() => receipt), answer: vi.fn(async () => {}), sendIce: vi.fn(async () => 'relay' as const),
    reject: vi.fn(async () => {}), hangup: vi.fn(async () => {}), free: vi.fn(),
  };
  const cipher: BrowserCallCipher = {
    seal: vi.fn(async ({ kind }) => new Uint8Array([kind === 'offer' ? 18 : 19])),
    open: vi.fn(async () => ({ kind: 'answer' as const, sdp: 'remote-sdp' })),
  };
  const call = new BrowserRelayCall({
    callId: 'call-1', local, remote: directoryDevice, wire, cipher,
    getGrant: async () => ({ turnUrls: ['turn:127.0.0.1:3478'], turnUsername: 'fixture',
      turnCredential: 'fixture', expiresAt: Date.now() + 60_000 }),
    onTrack() {}, onError: vi.fn(),
  });
  const opening = call.invite(async () => ({ getTracks: () => [track] }) as unknown as MediaStream);
  await vi.waitFor(() => expect(wire.invite).toHaveBeenCalledWith(new Uint8Array([18])));
  expect(cipher.seal).toHaveBeenCalledWith({ kind: 'offer', sdp: 'local-sdp' }, { callId: 'call-1', sender: local, recipient: remote });
  expect(wire.sendIce).not.toHaveBeenCalled();
  releaseOffer('relay');
  await expect(opening).resolves.toBe('relay');
  await vi.waitFor(() => expect(wire.sendIce).toHaveBeenCalledWith(new Uint8Array([19])));
  const answer = { kind: 'signal', callId: 'call-1', appId: '7', senderAccountId: remote.accountId,
    senderDeviceId: remote.deviceId, targetAccountId: local.accountId, targetDeviceId: local.deviceId,
    signalType: 'answer', encryptedSignal: new Uint8Array([20]), createdAt: '1800000000000' } as const;
  await expect(call.receive({ ...answer, senderDeviceId: '53' })).resolves.toBe(false);
  expect(cipher.open).not.toHaveBeenCalled();
  await expect(call.receive(answer)).resolves.toBe(true);
  expect(peer.setRemoteDescription).toHaveBeenCalledWith({ type: 'answer', sdp: 'remote-sdp' });
  await call.receive({ kind: 'terminal', callId: 'call-1', state: 'ended' });
  expect(track.stop).toHaveBeenCalledOnce();
  expect(wire.free).toHaveBeenCalledOnce();
  expect(wire.hangup).not.toHaveBeenCalled();
});

it.each([
  { kind: 'offer', acknowledged: true },
  { kind: 'answer', acknowledged: false },
] as const)('should stop media and wait for a pending $kind before signaling hangup', async ({ kind, acknowledged }) => {
  const local = { appId: '7', accountId: '8', deviceId: '9' };
  const remote = { appId: '7', accountId: '10', deviceId: '11' };
  const track = { stop: vi.fn() };
  const peer = {
    addEventListener() {}, close: vi.fn(), getSenders: () => [], addTrack: vi.fn(),
    createOffer: async () => ({ sdp: 'local-offer', type: 'offer' }),
    createAnswer: async () => ({ sdp: 'local-answer', type: 'answer' }),
    setLocalDescription: vi.fn(async () => {}), setRemoteDescription: vi.fn(async () => {}),
  };
  vi.stubGlobal('RTCPeerConnection', class { constructor() { return peer; } });
  let confirm!: () => void;
  let timeout!: (reason: Error) => void;
  const sending = new Promise<void>((resolve, reject) => { confirm = resolve; timeout = reject; });
  const wire: Wire2P2pCall = {
    invite: vi.fn(async () => { await sending; return 'relay' as const; }),
    answer: vi.fn(() => sending), sendIce: vi.fn(async () => 'relay' as const),
    reject: vi.fn(async () => {}), hangup: vi.fn(async () => {}), free: vi.fn(),
  };
  const call = new BrowserRelayCall({
    callId: 'pending-description', local, remote, wire,
    cipher: { seal: async () => new Uint8Array([42]), open: async () => ({ kind: 'offer', sdp: 'remote-sdp' }) },
    getGrant: async () => ({ turnUrls: ['turn:127.0.0.1:3478'], turnUsername: 'fixture',
      turnCredential: 'fixture', expiresAt: Date.now() + 60_000 }),
    onTrack() {}, onError: vi.fn(),
  });
  const capture = async () => ({ getTracks: () => [track] }) as unknown as MediaStream;
  const negotiation = kind === 'offer' ? call.invite(capture) : call.accept({
    kind: 'signal', callId: 'pending-description', appId: local.appId, signalType: 'offer',
    senderAccountId: remote.accountId, senderDeviceId: remote.deviceId,
    targetAccountId: local.accountId, targetDeviceId: local.deviceId,
    encryptedSignal: new Uint8Array([50]), createdAt: '1800000000000',
  }, capture);
  const negotiationResult = negotiation.catch((error: unknown) => error);
  await vi.waitFor(() => expect(kind === 'offer' ? wire.invite : wire.answer).toHaveBeenCalledOnce());

  const ended = call.hangup();
  expect(track.stop).toHaveBeenCalledOnce();
  expect(peer.close).toHaveBeenCalledOnce();
  expect(call.isOpen()).toBe(false);
  expect(wire.hangup).not.toHaveBeenCalled();
  expect(wire.free).not.toHaveBeenCalled();

  if (acknowledged) confirm(); else timeout(new Error('Signaling receipt timed out'));
  expect(await negotiationResult).toMatchObject({ message: acknowledged
    ? 'The browser call is closed' : 'Signaling receipt timed out' });
  await ended;
  await call.hangup();
  expect(wire.hangup).toHaveBeenCalledOnce();
  expect(wire.free).toHaveBeenCalledOnce();
  expect(wire.sendIce).not.toHaveBeenCalled();
});

it.each(['offer', 'answer'] as const)('should end the remote call when its submitted %s loses the receipt', async (kind) => {
  const local = { appId: '7', accountId: '8', deviceId: '9' };
  const remote = { appId: '7', accountId: '10', deviceId: '11' };
  const track = { stop: vi.fn() };
  const peer = {
    addEventListener() {}, close: vi.fn(), getSenders: () => [], addTrack: vi.fn(),
    createOffer: async () => ({ sdp: 'local-offer', type: 'offer' }),
    createAnswer: async () => ({ sdp: 'local-answer', type: 'answer' }),
    setLocalDescription: vi.fn(async () => {}), setRemoteDescription: vi.fn(async () => {}),
  };
  vi.stubGlobal('RTCPeerConnection', class { constructor() { return peer; } });
  const lostReceipt = new Error('Signaling receipt lost after submission');
  let confirmHangup!: () => void;
  const hangup = new Promise<void>((resolve) => { confirmHangup = resolve; });
  const wire: Wire2P2pCall = {
    invite: vi.fn(async () => { throw lostReceipt; }), answer: vi.fn(async () => { throw lostReceipt; }),
    sendIce: vi.fn(async () => 'relay' as const), reject: vi.fn(async () => {}),
    hangup: vi.fn(() => hangup), free: vi.fn(),
  };
  const call = new BrowserRelayCall({
    callId: 'lost-receipt', local, remote, wire,
    cipher: { seal: async () => new Uint8Array([42]), open: async () => ({ kind: 'offer', sdp: 'remote-sdp' }) },
    getGrant: async () => ({ turnUrls: ['turn:127.0.0.1:3478'], turnUsername: 'fixture',
      turnCredential: 'fixture', expiresAt: Date.now() + 60_000 }),
    onTrack() {}, onError: vi.fn(),
  });
  const capture = async () => ({ getTracks: () => [track] }) as unknown as MediaStream;
  const negotiation = kind === 'offer' ? call.invite(capture) : call.accept({
    kind: 'signal', callId: 'lost-receipt', appId: local.appId, signalType: 'offer',
    senderAccountId: remote.accountId, senderDeviceId: remote.deviceId,
    targetAccountId: local.accountId, targetDeviceId: local.deviceId,
    encryptedSignal: new Uint8Array([50]), createdAt: '1800000000000',
  }, capture);
  try {
    await expect(negotiation).rejects.toBe(lostReceipt);
    expect(track.stop).toHaveBeenCalledOnce();
    expect(peer.close).toHaveBeenCalledOnce();
    expect(call.isOpen()).toBe(false);
    expect(wire.hangup).toHaveBeenCalledOnce();
    expect(wire.free).not.toHaveBeenCalled();
    expect(wire.sendIce).not.toHaveBeenCalled();
  } finally { confirmHangup(); }
  await vi.waitFor(() => expect(wire.free).toHaveBeenCalledOnce());
});

it('should acknowledge the same answer and ICE received again without repeating WebRTC changes', async () => {
  const local = { appId: '7', accountId: '8', deviceId: '9' };
  const remote = { appId: '7', accountId: '10', deviceId: '11' };
  const wire: Wire2P2pCall = {
    invite: vi.fn(async () => 'relay' as const), answer: vi.fn(async () => {}), sendIce: vi.fn(async () => 'relay' as const),
    reject: vi.fn(async () => {}), hangup: vi.fn(async () => {}), free: vi.fn(),
  };
  const peer = {
    addEventListener() {}, close: vi.fn(), getSenders: () => [],
    createOffer: async () => ({ sdp: 'local-offer', type: 'offer' }),
    setLocalDescription: vi.fn(async () => {}),
    remoteDescription: null as RTCSessionDescriptionInit | null,
    setRemoteDescription: vi.fn(async (description: RTCSessionDescriptionInit) => { peer.remoteDescription = description; }),
    addIceCandidate: vi.fn(async (_candidate: RTCIceCandidateInit) => {}),
  };
  vi.stubGlobal('RTCPeerConnection', class { constructor() { return peer; } });
  const cipher: BrowserCallCipher = {
    seal: vi.fn(async () => new Uint8Array([1])),
    open: vi.fn<BrowserCallCipher['open']>(async (bytes, _route, kind) => kind === 'answer' ? { kind: 'answer', sdp: 'remote-answer' } : {
      kind: 'ice', candidate: { candidate: `candidate:${bytes[0]} 1 udp 123 192.0.2.1 5000 typ relay`, sdpMid: '0' },
    }),
  };
  const call = new BrowserRelayCall({
    callId: 'call-replay', local, remote, wire, cipher,
    getGrant: async () => ({ turnUrls: ['turn:127.0.0.1:3478'], turnUsername: 'fixture',
      turnCredential: 'fixture', expiresAt: Date.now() + 60_000 }),
    onTrack() {}, onError: vi.fn(),
  });
  const event = (signalType: 'answer' | 'ice', byte: number): Wire2P2pOnlineSignal => ({
    kind: 'signal', callId: 'call-replay', appId: local.appId, senderAccountId: remote.accountId,
    senderDeviceId: remote.deviceId, targetAccountId: local.accountId, targetDeviceId: local.deviceId,
    signalType, encryptedSignal: new Uint8Array([byte]), createdAt: '1800000000000',
  });
  const replay = (original: Wire2P2pOnlineSignal) => ({
    ...original, encryptedSignal: original.encryptedSignal.slice(), createdAt: '1800000000001',
  });
  try {
    await call.invite(async () => ({ getTracks: () => [] }) as unknown as MediaStream);
    const earlyIce = event('ice', 20);
    expect(await Promise.all([call.receive(earlyIce), call.receive(replay(earlyIce))])).toEqual([true, true]);
    expect(peer.addIceCandidate).not.toHaveBeenCalled();
    const answer = event('answer', 30);
    expect(await call.receive(answer)).toBe(true);
    expect(peer.addIceCandidate).toHaveBeenCalledOnce();
    expect(await call.receive(replay(answer))).toBe(true);
    expect(await call.receive(event('answer', 31))).toBe(false);

    const laterIce = event('ice', 21);
    peer.addIceCandidate.mockRejectedValueOnce(new Error('candidate temporarily unavailable'));
    await expect(call.receive(laterIce)).rejects.toThrow('candidate temporarily unavailable');
    expect(await call.receive(replay(laterIce))).toBe(true);
    expect(await call.receive(replay(laterIce))).toBe(true);
    expect(await call.receive({ ...replay(laterIce), senderDeviceId: '99' })).toBe(false);
    expect(peer.setRemoteDescription).toHaveBeenCalledOnce();
    expect(peer.addIceCandidate.mock.calls.map(([candidate]) => candidate.candidate?.split(' ')[0]))
      .toEqual(['candidate:20', 'candidate:21', 'candidate:21']);
    expect(vi.mocked(cipher.open).mock.calls.map(([bytes]) => bytes[0])).toEqual([20, 30, 21, 21]);
  } finally { call.close(); }
});

it('should close on a remote terminal event while the media permission prompt is pending', async () => {
  const peer = { addEventListener() {}, close: vi.fn() };
  vi.stubGlobal('RTCPeerConnection', class { constructor() { return peer; } });
  const local = { appId: '7', accountId: '8', deviceId: '9' };
  const remote = { appId: '7', accountId: '10', deviceId: '11' };
  const wire: Wire2P2pCall = {
    invite: vi.fn(async () => 'relay' as const), answer: vi.fn(async () => {}), sendIce: vi.fn(async () => 'relay' as const),
    reject: vi.fn(async () => {}), hangup: vi.fn(async () => {}), free: vi.fn(),
  };
  const call = new BrowserRelayCall({
    callId: 'incoming-1', local, remote, wire,
    cipher: { seal: vi.fn(), open: async () => ({ kind: 'offer', sdp: 'remote-sdp' }) },
    getGrant: async () => ({ turnUrls: ['turn:127.0.0.1:3478'], turnUsername: 'fixture',
      turnCredential: 'fixture', expiresAt: Date.now() + 60_000 }),
    onTrack() {}, onError: vi.fn(),
  });
  let permissionGranted!: (stream: MediaStream) => void;
  const capture = vi.fn(() => new Promise<MediaStream>((resolve) => { permissionGranted = resolve; }));
  const queued = call.accept({ kind: 'signal', callId: 'incoming-1', appId: '7',
    senderAccountId: '10', senderDeviceId: '11', targetAccountId: '8', targetDeviceId: '9',
    signalType: 'offer', encryptedSignal: new Uint8Array([42]), createdAt: '1800000000000' }, capture);
  const result = expect(queued).rejects.toThrow('The browser call is closed');
  await vi.waitFor(() => expect(capture).toHaveBeenCalledOnce());
  await call.receive({ kind: 'terminal', callId: 'incoming-1', state: 'ended' });
  const track = { stop: vi.fn() };
  permissionGranted({ getTracks: () => [track] } as unknown as MediaStream);
  await result;
  expect(track.stop).toHaveBeenCalledOnce();
  expect(peer.close).toHaveBeenCalledOnce();
  expect(wire.free).toHaveBeenCalledOnce();
  expect(wire.answer).not.toHaveBeenCalled();
});
