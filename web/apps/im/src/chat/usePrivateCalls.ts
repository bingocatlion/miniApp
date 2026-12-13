import { useEffect, useEffectEvent, useRef, useState } from 'react';
import type { Wire2RegisteredCallDevice } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call-directory';
import type { Wire2P2pCallEvent, Wire2P2pOnlineSignal } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call-events';
import type { BrowserCallAccess } from '../sdk/browserCallAccess';
import { IncomingCallCaptureError, type BrowserRelayCall } from '../sdk/browserRelayCall';
import type { ConfirmedImScope } from '../session/scope';
import type { PrivateMessagingPort } from './contracts';

type CallPeer = { userId: string; label: string };
type CallDevice = Pick<Wire2RegisteredCallDevice, 'appId' | 'accountId' | 'deviceId'>;
type CallPicker = { peer: CallPeer; status: 'loading' | 'ready' | 'error'; devices: readonly Wire2RegisteredCallDevice[] };
type CallView = {
  peer: CallPeer;
  status: 'incoming' | 'declining' | 'connecting' | 'active';
  media?: MediaStream;
  captureError?: string;
};
type CurrentCall = {
  id: string;
  device: CallDevice;
  offer?: Wire2P2pOnlineSignal;
  offerAuthenticated?: boolean;
  pendingIce: Wire2P2pOnlineSignal[];
  controller?: BrowserRelayCall;
  action?: 'invite' | 'accept' | 'reject';
  offerHandled?: boolean;
  timer?: ReturnType<typeof setTimeout>;
};
const CALL_SETUP_TIMEOUT_MS = 60_000;
const MAX_PENDING_ICE = 128;
const MAX_RECENT_CALLS = 128;

/** Owns call presentation and dispatch for the authenticated private workspace. */
export function usePrivateCalls(calls: BrowserCallAccess | undefined, scope: ConfirmedImScope, connected: boolean, port: PrivateMessagingPort) {
  const [picker, setPicker] = useState<CallPicker | null>(null);
  const [call, setCall] = useState<CallView | null>(null);
  const [notice, setNotice] = useState('');
  const lookup = useRef<object | null>(null);
  const current = useRef<CurrentCall | null>(null);
  const completedCalls = useRef(new Set<string>());
  const missedOffers = useRef(new Set<string>());

  /** Processes a single device-scoped notification and reports whether it may be acknowledged. */
  const receive = useEffectEvent(async (event: Wire2P2pCallEvent, signal: AbortSignal): Promise<boolean> => {
    if (signal.aborted || !connected) return false;
    const operation = current.current;
    if (event.kind === 'terminal') {
      remember(completedCalls.current, event.callId);
      if (operation?.id === event.callId) {
        finish()?.controller?.close();
        if (!operation.offer || operation.offerAuthenticated) {
          setNotice(event.state === 'rejected' ? '通话已被拒接。' : '对方已结束通话。');
        }
      }
      return true;
    }
    if (event.appId !== scope.appId || event.targetAccountId !== scope.userId
      || `dev_${event.targetDeviceId}` !== scope.deviceRef || event.senderAccountId === scope.userId) return false;
    if (completedCalls.current.has(event.callId)) return true;
    if (operation?.id === event.callId) {
      if (operation.device.accountId !== event.senderAccountId || operation.device.deviceId !== event.senderDeviceId) return false;
      if (event.signalType === 'offer') return operation.offerHandled === true;
      if (operation.action && operation.controller) return operation.controller.receive(event);
      if (event.signalType === 'ice' && operation.pendingIce.length < MAX_PENDING_ICE) {
        const bytes = event.encryptedSignal;
        const queued = operation.pendingIce.some(({ encryptedSignal }) =>
          encryptedSignal.length === bytes.length && bytes.every((byte, index) => byte === encryptedSignal[index]));
        if (!queued) operation.pendingIce.push({ ...event, encryptedSignal: bytes.slice() });
      }
      return false;
    }
    if (!calls || operation || event.signalType !== 'offer' || missedOffers.current.has(event.callId)) return false;
    const device = { appId: event.appId, accountId: event.senderAccountId, deviceId: event.senderDeviceId };
    const offer = { ...event, encryptedSignal: event.encryptedSignal.slice() };
    const incoming: CurrentCall = {
      id: event.callId, device, offer, pendingIce: [],
    };
    current.current = incoming;
    timeSetup(incoming);
    try {
      const controller = await openController(calls, incoming);
      if (!controller) return false;
      signal.throwIfAborted();
      await controller.verifyIncomingOffer(offer);
      signal.throwIfAborted();
    } catch {
      if (current.current === incoming) finish()?.controller?.close();
      console.debug('im_call_offer_unverified');
      return false;
    }
    if (current.current !== incoming) return false;
    incoming.offerAuthenticated = true;
    cancel();
    setNotice('');
    setCall({ peer: { userId: device.accountId, label: `用户 ${device.accountId}` }, status: 'incoming' });
    void port.verifyPeer(device.accountId).then((peer) => {
      if (current.current !== incoming || signal.aborted || peer.userId !== device.accountId) return;
      setCall((view) => view && { ...view, peer: { userId: device.accountId, label: peer.displayName } });
    }).catch(() => console.debug('im_call_peer_name_unavailable'));
    return false;
  });

  useEffect(() => {
    setPicker(null);
    setCall(null);
    setNotice('');
    const lifetime = new AbortController();
    const unlisten = calls?.listen({
      onEvent: async (event, signal) => !lifetime.signal.aborted && await receive(event, signal),
      onError: () => console.debug('im_call_events_unavailable'),
    });
    return () => {
      lifetime.abort();
      lookup.current = null;
      const retiring = current.current;
      current.current = null;
      clearTimeout(retiring?.timer);
      completedCalls.current = new Set();
      missedOffers.current = new Set();
      retiring?.controller?.close();
      unlisten?.();
    };
  }, [calls, scope]);

  /** Ends local activity when the original authenticated WSS connection drops. */
  const disconnect = useEffectEvent(() => {
    cancel();
    if (current.current) {
      finish()?.controller?.close();
      setNotice('消息连接已断开，通话已结束。');
    }
  });
  useEffect(() => { if (!connected) disconnect(); }, [connected]);

  /** Loads only same-application registered relay devices for the chosen private account. */
  async function pick(peer: CallPeer): Promise<void> {
    if (!calls || !connected || lookup.current || current.current) return;
    setNotice('');
    const request = {};
    lookup.current = request;
    setPicker({ peer, status: 'loading', devices: [] });
    try {
      const devices = await calls.listDevices(peer.userId);
      if (lookup.current !== request) return;
      setPicker({ peer, status: 'ready', devices: devices.filter((device) => device.appId === scope.appId
        && device.accountId === peer.userId && device.relayOnly) });
    } catch {
      if (lookup.current !== request) return;
      console.debug('im_call_devices_unavailable');
      setPicker({ peer, status: 'error', devices: [] });
    }
  }

  /** Discards the directory request so a late result cannot reopen a closed picker. */
  function cancel(): void {
    lookup.current = null;
    setPicker(null);
  }

  /** Uses the exact chosen device and captures media only after an explicit user action. */
  async function start(deviceId: string, video: boolean): Promise<void> {
    const device = picker?.devices.find((item) => item.deviceId === deviceId);
    if (!calls || !connected || current.current || !picker || !device) return;
    const operation: CurrentCall = { id: crypto.randomUUID(), device, pendingIce: [] };
    current.current = operation;
    setCall({ peer: picker.peer, status: 'connecting' });
    cancel();
    timeSetup(operation);
    await open(operation, 'invite', video);
  }

  /** Handles an explicit recipient decision without changing the original caller or device. */
  async function answer(action: 'accept' | 'reject', video = false): Promise<void> {
    const operation = current.current;
    if (!connected || !operation?.offerAuthenticated || operation.action) return;
    setCall((view) => view && { ...view, captureError: undefined, status: action === 'reject' ? 'declining' : 'connecting' });
    await open(operation, action, video);
  }

  /** Attaches media callbacks only to the current device-bound signaling handle. */
  async function openController(access: BrowserCallAccess, operation: CurrentCall): Promise<BrowserRelayCall | undefined> {
    if (operation.controller) return operation.controller;
    const controller = await access.openCall(operation.id, operation.device, {
      onTrack(track) {
        if (current.current !== operation) return;
        setCall((view) => view && {
          ...view, media: new MediaStream([...(view.media?.getTracks() ?? []), track]),
        });
      },
      onState(state) {
        if (current.current !== operation) return;
        if (state === 'connected') {
          clearTimeout(operation.timer);
          setCall((view) => view && { ...view, status: 'active' });
        } else if (state === 'failed') {
          void end();
          setNotice('通话连接异常，已结束通话。');
        } else if (state === 'disconnected') {
          setCall((view) => view && { ...view, status: 'connecting' });
          clearTimeout(operation.timer);
          timeSetup(operation);
        }
      },
      onError() {
        if (current.current !== operation) return;
        void end();
        setNotice('通话连接异常，已结束通话。');
      },
    });
    if (current.current !== operation) { controller.close(); return undefined; }
    operation.controller = controller;
    return controller;
  }

  /** Acquires the original handle and submits one selected action. */
  async function open(operation: CurrentCall, action: 'invite' | 'accept' | 'reject', video: boolean): Promise<void> {
    if (!calls) return;
    operation.action = action;
    try {
      const controller = await openController(calls, operation);
      if (!controller || current.current !== operation) return;
      const capture = () => navigator.mediaDevices.getUserMedia({ audio: true, video });
      if (action === 'reject') {
        await controller.reject();
        if (current.current !== operation) return;
        remember(completedCalls.current, operation.id);
        finish();
        return;
      }
      const offer = operation.offer;
      const negotiate = offer ? controller.accept(offer, capture) : controller.invite(capture);
      const ice = operation.pendingIce.splice(0);
      await Promise.all([negotiate, ...ice.map((event) => controller.receive(event))]);
      operation.offerHandled = true;
    } catch (error) {
      if (current.current !== operation) return;
      if (action === 'accept' && error instanceof IncomingCallCaptureError) {
        operation.action = undefined;
        setCall((view) => view && { ...view, status: 'incoming', captureError: '无法使用麦克风或摄像头。可以重新接听或拒接。' });
        return;
      }
      finish()?.controller?.close();
      console.debug('im_call_start_failed');
      setNotice(error instanceof DOMException && error.name === 'NotAllowedError'
        ? '无法使用麦克风或摄像头，请检查浏览器权限。'
        : action === 'reject' ? '暂时无法确认拒接，请重试。' : '暂时无法连接通话，请重试。');
    }
  }

  /** Removes the active call before awaiting its terminal acknowledgement. */
  function finish(): CurrentCall | null {
    const operation = current.current;
    current.current = null;
    clearTimeout(operation?.timer);
    setCall(null);
    return operation;
  }

  /** Cancels an opening handle or asks the remote peer to end the active call. */
  async function end(): Promise<void> {
    const operation = finish();
    const owner = completedCalls.current;
    try {
      if (operation?.controller) {
        await operation.controller.hangup();
        if (completedCalls.current === owner) remember(owner, operation.id);
      }
    }
    catch { console.debug('im_call_hangup_unconfirmed'); }
  }

  /** Bounds how long a call waits for a decision or working media on this page. */
  function timeSetup(operation: CurrentCall): void {
    operation.timer = setTimeout(() => {
      if (current.current !== operation) return;
      remember(missedOffers.current, operation.id);
      if (operation.action) void end();
      else finish()?.controller?.close();
      if (!operation.offer || operation.offerAuthenticated) setNotice('通话等待超时。');
    }, CALL_SETUP_TIMEOUT_MS);
  }

  return { picker, call, notice, pick, cancel, start, answer, end };
}

/** Suppresses recent replay without retaining unbounded call history. */
function remember(cache: Set<string>, id: string): void {
  cache.add(id);
  if (cache.size > MAX_RECENT_CALLS) {
    const oldest = cache.values().next();
    if (!oldest.done) cache.delete(oldest.value);
  }
}
