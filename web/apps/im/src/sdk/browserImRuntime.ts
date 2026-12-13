import type { AuthenticatedDeviceSession } from '../auth/identityHost';
import type { AttachmentByteRange, AttachmentUploads, MessageAttachment, ReadAttachment, ReadAttachmentRange, UploadedAttachment } from '../chat/contracts';
import type { ConfirmedImScope, ImRuntime } from '../session/ImSessionService';
import { createPrivateMessagingPort } from './privateMessaging';
import { HttpAuthDeviceSessionHost } from '../auth/httpAuthDeviceSessionHost';
import { observeAuthorizationLoss } from '../session/authorizationMonitor';
import { createBrowserMessagePush, supportsBrowserPush } from '../session/browserMessagePush';
import { putPresignedAttachment, putPresignedAttachmentPart, type AttachmentPutGrant } from './presignedAttachmentPut';
import { BrowserCallAccessOwner, type BrowserCallConnection } from './browserCallAccess';
import { bindBrowserCallDeviceKey } from './browserCallDeviceKey';
import { parseCallKeyRevision, verifyCallDeviceKeyProof, type BrowserCallKeyDirectory } from './browserCallDeviceKeyProof';
import { createImDiagnostics } from '../diagnostics';
import type { BrowserCallCipher, BrowserCallCipherFactory } from './browserRelayCall';
import type { Wire2AttachmentMultipartCheckpoint, Wire2AttachmentMultipartOptions } from '../../../../../sdk/bindings-wasm/types/wire2-outbox';
import type { MessagingClient as UpdatedMessagingClient } from '../../../../../sdk/bindings-wasm/types/index';

type BrowserSdk = typeof import('../../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js');
type CallSdk = Pick<UpdatedMessagingClient, 'registerWire2RelayCallEndpoint' | 'subscribeWire2P2pCalls' |
  'pullWire2P2pMailbox' | 'openWire2P2pCall' | 'listWire2CallDevices' | 'getWire2TurnGrant' |
  'publishWire2CallDeviceKey' | 'getWire2CallDeviceKey' | 'getWire2OwnCallKeyRevision'>;
type Client = InstanceType<BrowserSdk['MessagingClient']> & CallSdk
  & Partial<Pick<UpdatedMessagingClient, 'downloadWire2AttachmentRange'>> & {
  downloadWire2Attachment?(
    origin: string, wireAppRef: string, deviceSession: string, noisePrivateKey: Uint8Array,
    signDeviceProof: AuthenticatedDeviceSession['signer']['sign'], fileId: string,
    sizeBytes: string, mimeType: string, signal: AbortSignal,
  ): Promise<Uint8Array>;
  uploadWire2Attachment?(
    origin: string, wireAppRef: string, deviceSession: string, noisePrivateKey: Uint8Array,
    signDeviceProof: AuthenticatedDeviceSession['signer']['sign'], conversation: string,
    id: string, filename: string, bytes: Uint8Array, signal: AbortSignal, onProgress: (uploadedBytes: number) => void,
    put?: (grant: AttachmentPutGrant) => Promise<string | null>,
    multipart?: Wire2AttachmentMultipartOptions,
  ): Promise<UploadedAttachment>;
  abortWire2MultipartAttachment?(
    origin: string, wireAppRef: string, deviceSession: string, noisePrivateKey: Uint8Array,
    signDeviceProof: AuthenticatedDeviceSession['signer']['sign'], fileId: string, uploadId: string,
  ): Promise<void>;
  queueWire2Attachment?(conversation: string, id: string, fileId: string, kind: UploadedAttachment['kind'], caption: string): Promise<void>;
};
let initialized: Promise<BrowserSdk> | undefined;

/** Loads the generated public WASM bundle once, allowing a failed load to be retried. */
function loadBrowserSdk(): Promise<BrowserSdk> {
  if (!initialized) {
    const pending = import('../../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js').then(async (sdk) => {
      await sdk.default();
      return sdk;
    });
    initialized = pending;
    void pending.catch(() => { if (initialized === pending) initialized = undefined; });
  }
  return initialized;
}

/** Reads a lossless server-confirmed identity from one client instance. */
async function confirmedScope(client: Client): Promise<ConfirmedImScope | null> {
  const scope = await client.getConfirmedImScope();
  if (scope === null) return null;
  if (!scope || typeof scope.appId !== 'string' || typeof scope.userId !== 'string' || typeof scope.deviceRef !== 'string') {
    throw new Error('SDK returned an invalid confirmed IM scope');
  }
  return { appId: scope.appId, userId: scope.userId, deviceRef: scope.deviceRef };
}

/** Checks account, application and device before reusing any admitted workspace. */
function matchesScope(current: ConfirmedImScope | null, expected: ConfirmedImScope): boolean {
  return current?.appId === expected.appId && current.userId === expected.userId && current.deviceRef === expected.deviceRef;
}

/** Releases one browser SDK instance after its reader has stopped. */
async function closeClient(client: Client): Promise<void> {
  try { await client.disconnect(); }
  finally { client.free(); }
}

/** Opens platform IM through the same-origin host; credentials remain in SDK and session memory. */
export async function createBrowserImRuntime(session: AuthenticatedDeviceSession, callCipher?: BrowserCallCipher | BrowserCallCipherFactory,
  observe = createImDiagnostics()): Promise<ImRuntime> {
  const authority = new HttpAuthDeviceSessionHost(import.meta.env.VITE_IM_AUTH_HOST_PATH ?? '/api/im-auth', observe);
  const config = await authority.getImConfiguration();
  if (!config || typeof config !== 'object' || !('wireAppRef' in config)
    || typeof config.wireAppRef !== 'string' || !config.wireAppRef.trim()) {
    throw new Error('IM public configuration is unavailable');
  }
  const sdk = await loadBrowserSdk();
  const auth = new sdk.AuthManager(location.origin);
  const wireAppRef = config.wireAppRef;
  const attachmentOrigin = 'attachmentUploadOrigin' in config && typeof config.attachmentUploadOrigin === 'string'
    ? config.attachmentUploadOrigin : undefined;
  const stagedMultipart = new Map<string, { conversation: string; checkpoint: Wire2AttachmentMultipartCheckpoint }>();
  let client: Client = new sdk.MessagingClient(location.origin, auth);
  let closed = false;
  let stopAuthority: (() => void) | undefined;
  let reportAuthorizationLoss: (() => void) | undefined;
  let stopConnectivity: (() => void) | undefined;
  let recovery: Promise<boolean> | undefined;
  const retiringClients = new Set<Promise<void>>();
  let calls: BrowserCallAccessOwner | undefined;
  let callCipherLifetime: AbortController | undefined;
  /** Matches both the registered device and its account before admitting or describing the session. */
  const inspectAuthorization = async () => {
    if (closed) return null;
    const current = await authority.inspectNativeSession(session.deviceSession);
    return !closed && current?.userRef === session.userRef && current.deviceKeyRef === session.deviceKeyRef ? current : null;
  };
  const checkAuthorization = async () => !!await inspectAuthorization();
  /** Uses the currently admitted device and drops every result from a replaced Wire2 link. */
  const callKeyDirectory = (scope: ConfirmedImScope, lifetime: AbortSignal): BrowserCallKeyDirectory | undefined => {
    if (!client.publishWire2CallDeviceKey || !client.getWire2CallDeviceKey) return undefined;
    const requireCurrent = async (source: Client) => {
      lifetime.throwIfAborted();
      const current = await confirmedScope(source);
      lifetime.throwIfAborted();
      if (closed || client !== source || !matchesScope(current, scope)) throw new Error('The call key connection changed');
    };
    return {
      ...(client.getWire2OwnCallKeyRevision && {
        async ownRevision() {
          const source = client;
          await requireCurrent(source);
          if (!source.getWire2OwnCallKeyRevision) throw new Error('The SDK cannot read the local call key revision');
          const revision = await source.getWire2OwnCallKeyRevision();
          await requireCurrent(source);
          return parseCallKeyRevision(revision).toString();
        },
      }),
      async authorizationExpiresAt() {
        const source = client;
        await requireCurrent(source);
        const inspected = await inspectAuthorization();
        await requireCurrent(source);
        if (!inspected) throw new Error('Call device authorization changed');
        return inspected.expiresAt;
      },
      async publish(proof) {
        const { owner, revision, expiresAt } = proof;
        if (!matchesScope(owner, scope) || owner.deviceKeyRef !== session.deviceKeyRef) {
          throw new Error('The call key proof belongs to a different device');
        }
        const publication = { deviceKeyRef: owner.deviceKeyRef, revision, expiresAt,
          publicKey: proof.publicKey.slice(), signature: proof.signature.slice() };
        const source = client;
        await requireCurrent(source);
        if (!source.publishWire2CallDeviceKey) throw new Error('The SDK cannot publish call keys');
        const receipt = await source.publishWire2CallDeviceKey(location.origin, session.deviceSession, undefined,
          session.noisePrivateKey, publication, (input) => session.signer.sign(input));
        await requireCurrent(source);
        if (receipt.revision !== revision) throw new Error('The call key receipt has a different revision');
        return receipt;
      },
      async get(accountId, deviceId, revision) {
        const source = client;
        await requireCurrent(source);
        if (!source.getWire2CallDeviceKey) throw new Error('The SDK cannot read call keys');
        const key = await source.getWire2CallDeviceKey(accountId, deviceId, revision);
        await requireCurrent(source);
        if (!key) return null;
        if (key.appId !== scope.appId || key.accountId !== accountId || key.deviceId !== deviceId
          || (revision !== undefined && key.revision !== revision)) {
          throw new Error('The call key belongs to a different device or revision');
        }
        const owner = { appId: key.appId, userId: key.accountId, deviceRef: `dev_${key.deviceId}`, deviceKeyRef: key.deviceKeyRef };
        const statement = await verifyCallDeviceKeyProof({ ...key, owner }, owner,
          key.signingPublicKey, BigInt(Math.floor(Date.now() / 1000)));
        await requireCurrent(source);
        return statement;
      },
    };
  };
  /** Opens a scoped host adapter only after confirming live Auth and the SDK call connection. */
  const openCallCipher = async (scope: ConfirmedImScope): Promise<BrowserCallCipher | undefined> => {
    const authorized = await checkAuthorization().catch(() => {
      console.debug('im_call_authority_unavailable');
      return false;
    });
    if (!authorized) return undefined;
    if (typeof callCipher !== 'function') return callCipher;
    const lifetime = new AbortController();
    try {
      const verifiedScope = Object.freeze({ ...scope });
      const loadDeviceKey = bindBrowserCallDeviceKey(verifiedScope, session.deviceKeyRef, lifetime.signal,
        (input) => session.signer.sign(input));
      const cipher = callCipher(verifiedScope, lifetime.signal, loadDeviceKey, callKeyDirectory(verifiedScope, lifetime.signal));
      if (cipher) {
        callCipherLifetime = lifetime;
        return cipher;
      }
    } catch {
      console.debug('im_call_cipher_unavailable');
    }
    lifetime.abort();
    return undefined;
  };
  const privateChannel = createPrivateMessagingPort(sdk, client, () => closed);
  const port = privateChannel.port;
  const queueTextReply = port.queueTextReply;
  /** Discards reads tied to a closed or retired messaging connection. */
  const readAttachment = async (attachment: MessageAttachment, signal: AbortSignal, range?: AttachmentByteRange) => {
    const source = client;
    signal.throwIfAborted();
    if (closed) throw new Error('IM attachment link unavailable');
    const args = [location.origin, wireAppRef, session.deviceSession, session.noisePrivateKey,
      (input: Uint8Array) => session.signer.sign(input), attachment.fileId, attachment.sizeBytes, attachment.mimeType] as const;
    const read = range
      ? source.downloadWire2AttachmentRange?.(...args, range.start, range.end, signal)
      : source.downloadWire2Attachment?.(...args, signal);
    if (!read) throw new Error('IM attachment link unavailable');
    const bytes = await read;
    signal.throwIfAborted();
    if (closed || client !== source) throw new Error('IM attachment link retired');
    return bytes;
  };
  const attachmentUploads: AttachmentUploads = {
    /** Transfers bytes with the same SDK instance that proved the current account. */
    async upload(conversation, id, file, signal, onProgress) {
      /** Releases a retained checkpoint before the SDK takes ownership of cancellation. */
      const cancelPreparation = () => {
        void attachmentUploads.cancel?.(conversation, id).catch(() => console.debug('im_attachment_cancel_failed'));
      };
      if (signal.aborted) cancelPreparation();
      signal.throwIfAborted();
      signal.addEventListener('abort', cancelPreparation, { once: true });
      let buffer: ArrayBuffer;
      try {
        buffer = await file.arrayBuffer();
      } finally {
        signal.removeEventListener('abort', cancelPreparation);
      }
      signal.throwIfAborted();
      const bytes = new Uint8Array(buffer);
      const source = client;
      if (closed || !source.uploadWire2Attachment) throw new Error('IM upload link unavailable');
      const saved = stagedMultipart.get(id);
      if (saved && saved.conversation !== conversation) throw new Error('Attachment upload conversation changed');
      const multipart: Wire2AttachmentMultipartOptions | undefined = attachmentOrigin && file.size > 5 * 1024 * 1024
        && typeof source.abortWire2MultipartAttachment === 'function' ? {
          resume: saved?.checkpoint,
          put: (grant) => putPresignedAttachmentPart(attachmentOrigin, file, signal, grant),
          onCheckpoint: (checkpoint) => {
            if (!closed && !signal.aborted) stagedMultipart.set(id, { conversation, checkpoint });
          },
        } : undefined;
      const put = attachmentOrigin && file.size > 256 * 1024
        ? (grant: AttachmentPutGrant) => putPresignedAttachment(attachmentOrigin, file, signal, grant)
        : undefined;
      const uploaded = await source.uploadWire2Attachment(location.origin, wireAppRef, session.deviceSession,
        session.noisePrivateKey, (input) => session.signer.sign(input), conversation, id,
        file.name, bytes, signal, onProgress, put, multipart).finally(() => {
          if (signal.aborted) stagedMultipart.delete(id);
        });
      signal.throwIfAborted();
      if (closed || client !== source) throw new Error('IM upload link retired');
      if (!uploaded || typeof uploaded.fileId !== 'string'
        || !['photo', 'video', 'audio', 'file'].includes(uploaded.kind)) {
        throw new Error('Invalid attachment upload receipt');
      }
      stagedMultipart.delete(id);
      return uploaded;
    },
    /** Cancels the staged upload retained after a failed attempt. */
    async cancel(conversation, id) {
      const staged = stagedMultipart.get(id);
      const source = client;
      if (!staged || staged.conversation !== conversation || closed || !source.abortWire2MultipartAttachment) return;
      stagedMultipart.delete(id);
      await source.abortWire2MultipartAttachment(location.origin, wireAppRef, session.deviceSession,
        session.noisePrivateKey, (input) => session.signer.sign(input), staged.checkpoint.fileId, staged.checkpoint.uploadId);
    },
    /** Submits the verified reference to the current instance's durable outbox. */
    async queue(conversation, id, file, caption) {
      if (closed || !client.queueWire2Attachment) {
        throw Object.assign(new Error('IM attachment outbox unavailable'), { kind: 'NotReady' });
      }
      await client.queueWire2Attachment(conversation, id, file.fileId, file.kind, caption);
    },
  };
  /** Uses the existing Auth exchange and waits for the SDK's initial sync. */
  const configure = (target: Client) => target.configureProtocolRuntimeFromPlatform(location.origin, wireAppRef,
    session.deviceSession, undefined, session.noisePrivateKey, (input) => session.signer.sign(input), sdk.ImEncryption.Plain);
  /** Exposes call operations only when all required exports exist on the confirmed SDK instance. */
  const callConnection = (source: Client, scope: ConfirmedImScope): BrowserCallConnection | undefined => {
    const { registerWire2RelayCallEndpoint: register, subscribeWire2P2pCalls: subscribe, pullWire2P2pMailbox: pull,
      openWire2P2pCall: open, listWire2CallDevices: list, getWire2TurnGrant: grant } = source;
    if (!register || !subscribe || !pull || !open || !list || !grant) return;
    return {
      scope,
      register: () => register.call(source, location.origin, session.deviceSession, undefined,
        session.noisePrivateKey, (input) => session.signer.sign(input)),
      subscribe: () => subscribe.call(source),
      pull: (limit) => pull.call(source, limit),
      open: (callId, accountId, deviceId) => open.call(source, callId, accountId, deviceId),
      list: (accountId) => list.call(source, accountId),
      getGrant: () => grant.call(source),
    };
  };
  /** Publishes a new link only after proving it still belongs to the admitted account. */
  const recover = async (scope: ConfirmedImScope, isActive: () => boolean): Promise<boolean> => {
    if (!await checkAuthorization() || !isActive()) return false;
    const replacement = new sdk.MessagingClient(location.origin, auth);
    let installed = false;
    try {
      await configure(replacement);
      if (!isActive() || !matchesScope(await confirmedScope(replacement), scope)
        || !await checkAuthorization() || !isActive()) return false;
      const prior = client;
      privateChannel.replaceClient(replacement);
      client = replacement;
      installed = true;
      let callRetirement: Promise<void> | undefined;
      if (calls) {
        const next = callConnection(replacement, scope);
        callRetirement = next ? calls.replaceConnection(next) : calls.close();
      }
      // The previous client owns its exact deregistration. Keep it alive during cleanup and publish the new link immediately.
      const retirement = Promise.resolve(callRetirement)
        .catch(() => console.debug('im_call_link_cleanup_failed'))
        .then(() => closeClient(prior))
        .catch(() => console.debug('im_retired_wire2_cleanup_failed'));
      retiringClients.add(retirement);
      void retirement.then(() => retiringClients.delete(retirement));
      return true;
    } finally {
      if (!installed) await closeClient(replacement);
    }
  };
  const runtime: ImRuntime = {
    get calls() { return calls; },
    ...('browserPush' in config && config.browserPush === true && supportsBrowserPush() && {
      browserPush: createBrowserMessagePush(
        (operation) => authority.browserPush(session.deviceSession, operation), inspectAuthorization, () => !closed,
        JSON.stringify([wireAppRef, session.userRef, session.deviceKeyRef]),
      ),
    }),
    privateMessaging: {
      ...port,
      getHistory: (...args) => observe('history', () => port.getHistory(...args)),
      queueText: (...args) => observe('message-submit', () => port.queueText(...args)),
      ...(queueTextReply && { queueTextReply: (...args: Parameters<typeof queueTextReply>) =>
        observe('message-submit', () => queueTextReply(...args)) }),
      getDeliveryState: (...args) => observe('delivery-confirmation', () => port.getDeliveryState(...args), (value) => {
        if (value?.state === 'sent') return 'succeeded';
        if (value?.state === 'rejected') return 'rejected';
      }),
      ...(client.downloadWire2Attachment && { readAttachment: (...args: Parameters<ReadAttachment>) =>
        observe('attachment-download', () => readAttachment(...args)) }),
      ...(typeof client.downloadWire2AttachmentRange === 'function' && {
        readAttachmentRange: (...[attachment, range, signal]: Parameters<ReadAttachmentRange>) =>
          observe('attachment-download', () => readAttachment(attachment, signal, range)),
      }),
      ...(client.uploadWire2Attachment && client.queueWire2Attachment && { attachmentUploads: {
        ...attachmentUploads,
        upload: (...args: Parameters<AttachmentUploads['upload']>) => observe('attachment-upload', () => attachmentUploads.upload(...args)),
        queue: (...args: Parameters<AttachmentUploads['queue']>) => observe('message-submit', () => attachmentUploads.queue(...args)),
      } }),
    },
    checkAuthorization,
    /** Lets the account view recheck this device without exposing its credential or identity reference. */
    async readCurrentDevice() {
      const current = await inspectAuthorization();
      if (!current) { reportAuthorizationLoss?.(); return null; }
      return { expiresAt: current.expiresAt };
    },
    deviceManagement: {
      /** Reads device bindings belonging to this runtime's native credential. */
      async list() {
        if (closed) throw new Error('IM runtime is closed');
        const devices = await authority.listNativeDevices(session.deviceSession, session.deviceKeyRef);
        if (closed) throw new Error('IM runtime is closed');
        return devices;
      },
      /** Submits a single authorized logout for another device binding. */
      async logout(device) {
        if (closed || device.isCurrent || device.deviceKeyRef === session.deviceKeyRef) throw new Error('device logout unavailable');
        await authority.logoutNativeDevice(session.deviceSession, device);
      },
    },
    /** Observes explicit live Auth revocation without treating network failures as logout. */
    subscribeAuthorizationLoss(listener) {
      if (closed) throw new Error('IM runtime is closed');
      stopAuthority?.();
      reportAuthorizationLoss = listener;
      const stopPolling = observeAuthorizationLoss(checkAuthorization, listener);
      const stop = () => {
        stopPolling();
        if (stopAuthority === stop) {
          stopAuthority = undefined;
          reportAuthorizationLoss = undefined;
        }
      };
      stopAuthority = stop;
      return stop;
    },
    subscribeConnectivity(scope, listener) {
      if (closed) throw new Error('IM runtime is closed');
      stopConnectivity?.();
      let connected = true;
      let active = true;
      let pending = false;
      let delay = 1_000;
      let nextAttempt = 0;
      /** Publishes transient transport changes without ending the native login. */
      const publish = (online: boolean) => {
        if (active && connected !== online) {
          connected = online;
          console.debug('im_wire2_connectivity', online ? 'connected' : 'reconnecting');
          listener(online);
        }
      };
      /** Gives the current SDK link a recovery window before a scoped Auth reconnect. */
      const inspect = async () => {
        if (!active || pending) return;
        pending = true;
        try {
          const current = await confirmedScope(client).catch(() => null);
          if (!active) return;
          if (matchesScope(current, scope)) {
            nextAttempt = 0;
            delay = 1_000;
            publish(true);
            return;
          }
          publish(false);
          const now = performance.now();
          if (nextAttempt === 0) nextAttempt = now + delay;
          if (now < nextAttempt || recovery || navigator.onLine === false) return;
          const attempt = observe('reconnect', () => recover(scope, () => active && !closed),
            (connected) => connected ? 'succeeded' : 'unavailable');
          recovery = attempt;
          try {
            if (await attempt) publish(true);
          } catch { console.debug('im_wire2_reconnect_unavailable'); }
          finally {
            if (recovery === attempt) recovery = undefined;
            delay = connected ? 1_000 : Math.min(delay * 2, 15_000);
            nextAttempt = connected ? 0 : performance.now() + delay;
          }
        } finally { pending = false; }
      };
      const timer = setInterval(() => { void inspect(); }, 500);
      const stop = () => {
        active = false;
        clearInterval(timer);
        if (stopConnectivity === stop) stopConnectivity = undefined;
      };
      stopConnectivity = stop;
      void inspect();
      return stop;
    },
    /** Reads this instance's negotiated identity without using global diagnostics. */
    getConfirmedScope: () => confirmedScope(client),
    /** Stops synchronization and releases this instance's WASM handles once. */
    async close(): Promise<void> {
      if (closed) return;
      closed = true;
      stagedMultipart.clear();
      stopAuthority?.(); stopAuthority = undefined;
      stopConnectivity?.();
      privateChannel.release();
      const callsClosing = calls?.close().catch(() => console.debug('im_call_link_cleanup_failed'));
      callCipherLifetime?.abort();
      await callsClosing;
      await recovery?.catch(() => false);
      try {
        await closeClient(client);
      }
      finally {
        await Promise.all(retiringClients);
        auth.free();
      }
    },
  };
  try {
    await configure(client);
    if (callCipher) {
      const scope = await confirmedScope(client);
      const connection = scope && callConnection(client, scope);
      if (connection) {
        const cipher = await openCallCipher(connection.scope);
        if (cipher) calls = new BrowserCallAccessOwner(connection, cipher);
      }
    }
    return runtime;
  } catch (error) {
    await runtime.close();
    throw error;
  }
}
