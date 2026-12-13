import { afterEach, expect, it, vi } from 'vitest';
import { BrowserRelayMedia } from './browserRelayMedia';

afterEach(() => vi.unstubAllGlobals());

/** Fences the browser's asynchronous negotiation so the call can be closed at each boundary. */
function relayFixture() {
  const track = { stop: vi.fn() };
  const stream = { getTracks: () => [track] } as unknown as MediaStream;
  const connection = {
    addEventListener: vi.fn(), close: vi.fn(), addTrack: vi.fn(), getSenders: vi.fn(() => []),
    setRemoteDescription: vi.fn(async () => {}), setLocalDescription: vi.fn(async () => {}),
    createOffer: vi.fn(async () => ({ type: 'offer', sdp: 'v=0\r\n' })),
    createAnswer: vi.fn(async () => ({ type: 'answer', sdp: 'v=0\r\n' })),
  };
  vi.stubGlobal('RTCPeerConnection', class { constructor() { return connection; } });
  const call = new BrowserRelayMedia({ turnUrls: ['turn:127.0.0.1:3478'], turnUsername: 'fixture',
    turnCredential: 'fixture-password', expiresAt: Date.now() + 60_000 }, { onCandidate() {}, onTrack() {} });
  return { call, connection, stream, track };
}

it('should release captured tracks when the call ends before its queued offer attaches them', async () => {
  const { call, connection, stream, track } = relayFixture();
  const offer = call.createOffer(stream);
  call.close();
  await expect(offer).rejects.toThrow('The browser call is closed');
  expect(track.stop).toHaveBeenCalledOnce();
  expect(connection.addTrack).not.toHaveBeenCalled();
  expect(connection.close).toHaveBeenCalledOnce();
});

it('should release the answer stream if hangup happens during remote description processing', async () => {
  const { call, connection, stream, track } = relayFixture();
  let remoteStarted!: () => void;
  let finishRemote!: () => void;
  const received = new Promise<void>((resolve) => { remoteStarted = resolve; });
  const continuation = new Promise<void>((resolve) => { finishRemote = resolve; });
  connection.setRemoteDescription.mockImplementationOnce(() => {
    remoteStarted();
    return continuation;
  });
  const answer = call.acceptOffer('v=0\r\n', stream);
  await received;
  call.close();
  finishRemote();
  await expect(answer).rejects.toThrow('The browser call is closed');
  expect(track.stop).toHaveBeenCalledOnce();
  expect(connection.addTrack).not.toHaveBeenCalled();
});

it('should release a stream delivered by the permission prompt after the call has already ended', async () => {
  const { call, connection, stream, track } = relayFixture();
  call.close();
  await expect(call.createOffer(stream)).rejects.toThrow('The browser call is closed');
  expect(track.stop).toHaveBeenCalledOnce();
  expect(connection.createOffer).not.toHaveBeenCalled();
});
