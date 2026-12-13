import { AuthManager, ImEncryption, MessagingClient } from '../../types/index.js';
import {
  AuthManager as SourceAuthManager,
  ImEncryption as SourceImEncryption,
  MessagingClient as SourceMessagingClient,
} from '../../typescript/index.js';

/** Checks both entry points preserve decimal group IDs and distinguish info from roster revisions. */
export async function renameBasicGroup(
  messaging: MessagingClient | SourceMessagingClient, groupId: string, title: string,
): Promise<readonly [string, string]> {
  const current = await messaging.getWire2BasicGroupRoster(groupId);
  if (current.canEditInfo) await messaging.editWire2BasicGroupInfo(current.groupId, 'title', title);
  const updated = await messaging.getWire2BasicGroupRoster(groupId);
  return [updated.infoRevision, updated.memberRevision];
}

/** Checks typed offline events can drive signaling without narrowing the peer coordinates. */
export async function answerPendingCall(
  messaging: MessagingClient | SourceMessagingClient,
  prepareAnswer: (encryptedOffer: Uint8Array) => Promise<Uint8Array>,
): Promise<boolean> {
  const batch = await messaging.pullWire2P2pMailbox?.(4);
  if (!batch) return false;
  try {
    const item = batch.items[0];
    if (!item) return false;
    const event = await batch.readCallEvent(item.itemId);
    if (event?.kind !== 'signal' || event.signalType !== 'offer') return false;
    const call = await messaging.openWire2P2pCall?.(event.callId, event.senderAccountId, event.senderDeviceId);
    if (!call) return false;
    try {
      await call.answer(await prepareAnswer(event.encryptedSignal));
      return (await batch.acknowledge([item.itemId])).deletedItemIds.includes(item.itemId);
    } finally {
      call.free();
    }
  } finally {
    batch.free();
  }
}

/** Checks Auth-bound call registration and full-width device discovery in both declarations. */
export async function discoverCallDevices(
  messaging: MessagingClient | SourceMessagingClient,
  authOrigin: string,
  deviceSession: string,
  noiseKey: Uint8Array,
  sign: (input: Uint8Array) => Promise<Uint8Array>,
  account: string,
): Promise<readonly string[]> {
  const endpoint = await messaging.registerWire2RelayCallEndpoint?.(
    authOrigin, deviceSession, undefined, noiseKey, sign,
  );
  if (!endpoint) return [];
  try {
    const devices = await messaging.listWire2CallDevices?.(account);
    return devices?.map((device) => device.deviceId) ?? [];
  } finally {
    try { await endpoint.unregister(); }
    finally { endpoint.free(); }
  }
}

/** Checks the exact device ID and ciphertext type of live notifications in both declarations. */
export async function takeOnlineCallSignal(
  messaging: MessagingClient | SourceMessagingClient,
): Promise<{ device: string; bytes: Uint8Array } | null> {
  const stream = await messaging.subscribeWire2P2pCalls?.();
  if (!stream) return null;
  try {
    const event = await stream.recv();
    return event.kind === 'signal' ? { device: event.targetDeviceId, bytes: event.encryptedSignal } : null;
  } finally {
    stream.close();
    stream.free();
  }
}

/** Checks that both browser declaration entry points preserve scoped mailbox bytes and IDs. */
export async function confirmProcessedMailboxItem(
  messaging: MessagingClient | SourceMessagingClient,
  persist: (deviceId: string, bytes: Uint8Array) => Promise<void>,
): Promise<readonly string[]> {
  const batch = await messaging.pullWire2P2pMailbox?.(10);
  if (!batch) return [];
  try {
    const item = batch.items[0];
    if (!item) return [];
    await persist(item.targetDeviceId, item.encryptedPayload);
    return (await batch.acknowledge([item.itemId])).deletedItemIds;
  } finally {
    batch.free();
  }
}

/** Keeps both declaration entry points aligned for file upload, submission and download. */
export async function roundTripAttachment(
  messaging: MessagingClient | SourceMessagingClient,
  origin: string,
  app: string,
  deviceSession: string,
  noiseKey: Uint8Array,
  sign: (input: Uint8Array) => Promise<Uint8Array>,
  clientId: string,
  bytes: Uint8Array,
): Promise<Uint8Array> {
  const { signal } = new AbortController();
  const conversation = 'dm:41:42';
  const receipt = await messaging.uploadWire2Attachment(origin, app, deviceSession, noiseKey,
    sign, conversation, clientId, 'notes.txt', bytes, signal, (sent: number) => { void sent; },
    async (grant) => { void grant.headers['if-none-match']; return null; });
  await messaging.queueWire2Attachment(conversation, clientId, receipt.fileId, receipt.kind, '');
  return messaging.downloadWire2Attachment(origin, app, deviceSession, noiseKey, sign,
    receipt.fileId, String(bytes.length), 'application/octet-stream', signal);
}

/** Keeps both public declarations aligned for on-demand attachment playback reads. */
export function readAttachmentRange(
  messaging: MessagingClient | SourceMessagingClient,
  origin: string,
  app: string,
  deviceSession: string,
  noiseKey: Uint8Array,
  sign: (input: Uint8Array) => Promise<Uint8Array>,
  fileId: string,
  signal: AbortSignal,
): Promise<Uint8Array> {
  return messaging.downloadWire2AttachmentRange(origin, app, deviceSession, noiseKey, sign,
    fileId, '262145', 'audio/wav', '262142', '262144', signal);
}

/** Keeps the browser platform runtime declaration aligned with its WASM export. */
export async function configureBrowserPlatformRuntime(
  authOrigin: string,
  wireAppRef: string,
  deviceSession: string,
  noisePrivateKey: Uint8Array,
  signDeviceProof: (input: Uint8Array) => Uint8Array | Promise<Uint8Array>,
): Promise<void> {
  const auth = new AuthManager(authOrigin);
  const messaging = new MessagingClient(authOrigin, auth);
  await messaging.configureProtocolRuntimeFromPlatform(
    authOrigin,
    wireAppRef,
    deviceSession,
    undefined,
    noisePrivateKey,
    signDeviceProof,
    ImEncryption.Plain,
  );
  const scope: { appId: string; userId: string; deviceRef: string } | null = await messaging.getConfirmedImScope();
  if (scope) {
    const profile = await messaging.getImUserProfile(scope.userId);
    const users = await messaging.searchImUsers('username', 20);
    const exact: string = profile.userId;
    const expiresAt: number | undefined = profile.presence?.state === 'online' ? profile.presence.expiresAt : undefined;
    void exact; void users; void expiresAt;
  }
}

/** Keeps the maintained TypeScript declaration source aligned as well. */
export async function configureFromMaintainedTypescriptSource(
  authOrigin: string,
  wireAppRef: string,
  deviceSession: string,
  noisePrivateKey: Uint8Array,
  signDeviceProof: (input: Uint8Array) => Uint8Array | Promise<Uint8Array>,
): Promise<void> {
  const auth = new SourceAuthManager(authOrigin);
  const messaging = new SourceMessagingClient(authOrigin, auth);
  await messaging.configureProtocolRuntimeFromPlatform(
    authOrigin,
    wireAppRef,
    deviceSession,
    undefined,
    noisePrivateKey,
    signDeviceProof,
    SourceImEncryption.Plain,
  );
  const scope: { appId: string; userId: string; deviceRef: string } | null = await messaging.getConfirmedImScope();
  if (scope) {
    const profile = await messaging.getImUserProfile(scope.userId);
    const users = await messaging.searchImUsers('username', 20);
    const exact: string = profile.userId;
    const expiresAt: number | undefined = profile.presence?.state === 'online' ? profile.presence.expiresAt : undefined;
    void exact; void users; void expiresAt;
  }
}
