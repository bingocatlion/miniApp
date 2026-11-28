#!/usr/bin/env node
import http from 'node:http';
import { spawn } from 'node:child_process';
import { promises as fs } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const bindingsRoot = path.resolve(__dirname, '..');

function envRequired(key) {
  const value = process.env[key];
  if (!value || value.trim() === '') {
    throw new Error(`missing required env var: ${key}`);
  }
  return value;
}

function envInt(key) {
  const value = Number.parseInt(envRequired(key), 10);
  if (!Number.isFinite(value)) {
    throw new Error(`invalid integer env var ${key}`);
  }
  return value;
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function timeoutMsFor(key, fallback) {
  const parsed = Number.parseInt(process.env[key] || '', 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : fallback;
}

async function waitForHttpJson(url, timeoutMs = 10_000) {
  const deadline = Date.now() + timeoutMs;
  let lastError;
  while (Date.now() < deadline) {
    try {
      const remaining = Math.max(1, deadline - Date.now());
      const response = await fetchWithTimeout(url, Math.min(remaining, 1000));
      if (response.ok) {
        return await response.json();
      }
      lastError = new Error(`HTTP ${response.status}`);
    } catch (error) {
      lastError = error;
    }
    await sleep(100);
  }
  throw lastError ?? new Error(`timeout waiting for ${url}`);
}

async function requestJson(url, options = {}) {
  const response = await fetch(url, options);
  if (!response.ok) {
    const body = await response.text().catch(() => '');
    throw new Error(`HTTP ${response.status} from ${url}: ${body}`);
  }
  return response.json();
}

async function fetchWithTimeout(url, timeoutMs) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    return await fetch(url, { signal: controller.signal });
  } finally {
    clearTimeout(timer);
  }
}

function contentTypeFor(filePath) {
  if (filePath.endsWith('.html')) return 'text/html; charset=utf-8';
  if (filePath.endsWith('.js') || filePath.endsWith('.mjs')) return 'text/javascript; charset=utf-8';
  if (filePath.endsWith('.wasm')) return 'application/wasm';
  if (filePath.endsWith('.json')) return 'application/json; charset=utf-8';
  return 'application/octet-stream';
}

async function createHarnessServer(config) {
  // Smoke runners can point the browser at an isolated wasm-pack artifact.
  const root = process.env.WASM_HARNESS_ROOT
    ? path.resolve(process.env.WASM_HARNESS_ROOT)
    : bindingsRoot;
  const dartHarnessRoot = path.resolve(bindingsRoot, '../bindings-dart');
  const page = `<!doctype html>
<html>
<head><meta charset="utf-8"><title>Mp real backend WASM harness</title></head>
<body>
<script type="module">
const config = ${JSON.stringify(config)};
const operationTimeoutMs = Number(config.operationTimeoutMs || 30000);
const progress = [];
const report = (step, detail = {}) => {
  const entry = { step, detail, at: Date.now() };
  progress.push(entry);
  console.log('[mp-wasm-harness]', step, detail);
  fetch('/__harness_progress', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(entry),
  }).catch(() => {});
};
const done = (payload) => fetch('/__harness_done', {
  method: 'POST',
  headers: { 'content-type': 'application/json' },
  body: JSON.stringify(payload),
}).catch(() => {});

async function requestHarnessJson(url, options = {}) {
  const response = await fetch(url, options);
  if (!response.ok) {
    const body = await response.text().catch(() => '');
    throw new Error('HTTP ' + response.status + ' from ' + url + ': ' + body);
  }
  return response.json();
}

async function withTimeout(label, promise, timeoutMs = operationTimeoutMs) {
  let timer;
  try {
    return await Promise.race([
      promise,
      new Promise((_, reject) => {
        timer = setTimeout(() => {
          reject(new Error(label + ' timed out after ' + timeoutMs + 'ms'));
        }, timeoutMs);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

function metricNumber(snapshot, key) {
  const value = snapshot && snapshot[key];
  return typeof value === 'number' ? value : Number(value || 0);
}

function eventPayload(event) {
  const raw = event && (event.payloadJson || event.payload_json || '{}');
  if (typeof raw !== 'string' || raw.length === 0) {
    return {};
  }
  try {
    return JSON.parse(raw);
  } catch {
    return {};
  }
}

function newMessageContentFromEvent(event) {
  if (!event || event.kind !== 'new_message') {
    return null;
  }
  const payload = eventPayload(event);
  const message = payload && payload.message;
  return message && typeof message.content === 'string' ? message.content : null;
}

function messageContent(message) {
  return message && typeof message.content === 'string' ? message.content : null;
}

function formatHarnessError(error) {
  const formatted = {
    type: Object.prototype.toString.call(error),
    string: String(error),
  };
  if (error && typeof error === 'object') {
    for (const key of ['name', 'message', 'code', 'kind', 'payloadJson', 'payload_json', 'stack']) {
      const value = error[key];
      if (value !== undefined) {
        formatted[key] = typeof value === 'bigint' ? value.toString() : String(value);
      }
    }
    try {
      formatted.keys = Object.keys(error);
    } catch {}
    try {
      formatted.json = JSON.stringify(error);
    } catch (jsonError) {
      formatted.jsonError = String(jsonError);
    }
  }
  return formatted;
}

function installFetchDiagnostics(config) {
  if (!config.fetchDiagnostics) {
    return;
  }

  const originalFetch = globalThis.fetch.bind(globalThis);
  const logoutUrl = new URL('/api/v1/auth/logout', config.authApiEndpoint).toString();
  globalThis.fetch = async (input, init) => {
    const request = input instanceof Request ? input : new Request(input, init);
    if (request.url !== logoutUrl) {
      return originalFetch(input, init);
    }

    // Never emit bearer values; browser transport metadata is enough to debug CORS.
    report('fetch:logout:request', {
      url: request.url,
      method: request.method,
      mode: request.mode,
      credentials: request.credentials,
      header_names: Array.from(request.headers.keys()).sort(),
    });
    try {
      const response = await originalFetch(input, init);
      report('fetch:logout:response', {
        status: response.status,
        type: response.type,
        allow_origin: response.headers.get('access-control-allow-origin'),
      });
      return response;
    } catch (error) {
      report('fetch:logout:error', { error: formatHarnessError(error) });
      throw error;
    }
  };
}

async function probeLogoutFetch(config) {
  if (!config.fetchDiagnostics) {
    return;
  }

  try {
    const response = await globalThis.fetch(new URL('/api/v1/auth/logout', config.authApiEndpoint), {
      method: 'POST',
      headers: { Authorization: 'Bearer diagnostics-invalid' },
    });
    report('fetch:logout:probe', {
      status: response.status,
      type: response.type,
      allow_origin: response.headers.get('access-control-allow-origin'),
    });
  } catch (error) {
    report('fetch:logout:probe', { error: formatHarnessError(error) });
  }
}

async function waitForTooLongRecoveryEvents(events) {
  for (let attempt = 0; attempt < 50; attempt += 1) {
    const hasHistoryInvalidated = events.some((event) =>
      event.kind === 'history_invalidated' &&
      eventPayload(event).reason === 'updates_too_long_rebuild'
    );
    const hasDatabaseRebuilt = events.some((event) => event.kind === 'database_rebuilt');
    const hasSyncCompleted = events.some((event) => event.kind === 'sync_completed');
    if (hasHistoryInvalidated && hasDatabaseRebuilt && hasSyncCompleted) {
      return events
        .filter((event) =>
          event.kind === 'history_invalidated' ||
          event.kind === 'database_rebuilt' ||
          event.kind === 'sync_completed'
        )
        .map((event) => event.kind);
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  return events
    .filter((event) =>
      event.kind === 'history_invalidated' ||
      event.kind === 'database_rebuilt' ||
      event.kind === 'sync_completed'
    )
    .map((event) => event.kind);
}

async function waitForLiveNewMessage(events) {
  for (let attempt = 0; attempt < 80; attempt += 1) {
    const matched = events.find((event) => newMessageContentFromEvent(event) === config.expectedText);
    if (matched) {
      return matched;
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  return null;
}

async function waitForLiveMessage(messages) {
  for (let attempt = 0; attempt < 80; attempt += 1) {
    const matched = messages.find((message) => messageContent(message) === config.expectedText);
    if (matched) {
      return matched;
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  return null;
}

async function configureRuntime(messaging) {
  report('configure:start', { endpoint: config.apiEndpoint, appId: config.appId, receiverUserId: config.receiverUserId });
  await withTimeout('configure_protocol_runtime_with_app_id', messaging.configure_protocol_runtime_with_app_id(
    String(config.receiverUserId),
    'AUTH_JSON:' + config.receiverAuthJson,
    config.apiEndpoint,
    BigInt(config.appId),
  ));
  report('configure:done');
}

async function configureSenderRuntime(messaging) {
  report('sender:configure:start', { endpoint: config.senderApiEndpoint, appId: config.appId, senderUserId: config.senderUserId });
  await withTimeout('sender configure_protocol_runtime_with_app_id', messaging.configure_protocol_runtime_with_app_id(
    String(config.senderUserId),
    'AUTH_JSON:' + config.senderAuthJson,
    config.senderApiEndpoint,
    BigInt(config.appId),
  ));
  report('sender:configure:done');
}

function apiCodeFromError(error) {
  let text = String(error);
  if (error && typeof error === 'object') {
    const raw = error.apiCode ?? error.api_code ?? error.code;
    const parsed = Number(raw);
    if (Number.isInteger(parsed)) return parsed;
    if (typeof error.message === 'string') {
      text = error.message;
    }
  }
  const match = /API error:\\s*(\\d+)/i.exec(text);
  return match ? Number(match[1]) : 0;
}

async function requireApi501(operation, call) {
  try {
    await call();
  } catch (error) {
    const code = apiCodeFromError(error);
    if (code === 501) return;
    throw new Error(operation + ' returned API ' + code + ', expected 501: ' + JSON.stringify(formatHarnessError(error)));
  }
  throw new Error(operation + ' unexpectedly succeeded; expected API 501');
}

async function requireApi403(operation, call) {
  try {
    await call();
  } catch (error) {
    const code = apiCodeFromError(error);
    if (code === 403) return;
    throw new Error(operation + ' returned API ' + code + ', expected 403: ' + JSON.stringify(formatHarnessError(error)));
  }
  throw new Error(operation + ' unexpectedly succeeded; expected API 403');
}

async function getScopedHistory(messaging, label) {
  const before = messaging.get_hole_metrics_snapshot();
  report(label + ':metrics:before', before);
  report(label + ':history:start', { senderUserId: config.senderUserId });
  const messages = await withTimeout(label + ' get_message_history', messaging.get_message_history(20, String(config.senderUserId)));
  report(label + ':history:done', { count: Array.from(messages).length });
  const recovered = Array.from(messages).find((message) => message.content === config.expectedText);
  const after = messaging.get_hole_metrics_snapshot();
  report(label + ':metrics:after', after);
  return { before, after, messages: Array.from(messages), recovered };
}

async function waitForScopedHistory(messaging, label, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs;
  let attempt = 0;
  let latest = null;
  while (Date.now() <= deadline) {
    latest = await getScopedHistory(messaging, label + ':attempt' + attempt);
    if (latest.recovered) {
      report(label + ':recovered', { attempt, messageId: latest.recovered.id });
      return latest;
    }
    attempt += 1;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  return latest;
}

try {
  report('import:start');
  installFetchDiagnostics(config);
  await probeLogoutFetch(config);
  const wasm = await withTimeout('import wasm module', import('/pkg-web/mp_sdk_wasm.js'));
  report('import:done');
  report('wasm:init:start');
  await withTimeout(
    'initialize wasm module',
    wasm.default(),
    Number(config.initTimeoutMs || operationTimeoutMs),
  );
  report('wasm:init:done');
  const auth = new wasm.AuthManager(config.authApiEndpoint);
  report('auth:new:done');
  if (config.authAccessToken) {
    auth.set_token(config.authAccessToken);
    report('auth:token:set');
  }
  const messaging = new wasm.MessagingClient(config.apiEndpoint, auth);
  report('messaging:new:done');
  let senderMessaging = null;
  const requireE2eeQtsFailureMetrics = config.mode === 'e2ee_qts_decrypt_failure_metrics';
  const requireCrossClientOnlineReceive = config.mode === 'cross_client_online_receive';
  const requireAuthorizationTtl = config.mode === 'authorization_ttl';
  const requireInitConnectionForbidden = config.mode === 'init_connection_501';
  const updateEvents = [];
  const liveMessages = [];
  if (requireCrossClientOnlineReceive) {
    messaging.set_message_listener((message) => {
      const entry = {
        id: String(message.id || ''),
        from_user: String(message.from_user || ''),
        to_user: String(message.to_user || ''),
        content: String(message.content || ''),
      };
      liveMessages.push(entry);
      report('message:event', entry);
    });
    report('message_listener:registered');
  }
  if (config.mode === 'offline_difference_too_long_listener' || requireCrossClientOnlineReceive) {
    messaging.set_update_listener((event) => {
      updateEvents.push({
        kind: String(event.kind || ''),
        payloadJson: String(event.payloadJson || event.payload_json || '{}'),
      });
      report('update:event', updateEvents[updateEvents.length - 1]);
    });
    report('listener:registered');
  }
  if (config.mode === 'offline_difference_too_long_listener') {
    if (Number.isFinite(config.ptsTotalLimitOverride) && config.ptsTotalLimitOverride > 0) {
      messaging.set_get_difference_pts_total_limit_for_testing(config.ptsTotalLimitOverride);
      report('pts_total_limit_override:set', { limit: config.ptsTotalLimitOverride });
    }
  }
  if (config.mode === 'public_logout_success') {
    await withTimeout('public logout', auth.logout());
    if (await withTimeout('is_authenticated after public logout', auth.is_authenticated())) {
      throw new Error('WASM AuthManager retained local authentication after successful public Logout');
    }
    if (await withTimeout('get_token after public logout', auth.get_token()) !== null) {
      throw new Error('WASM AuthManager retained the access token after successful public Logout');
    }
    await done({ ok: true, mode: config.mode, local_token_cleared: true });
  } else if (config.mode === 'public_logout_503') {
    let error = null;
    try {
      await withTimeout('public logout expected 503', auth.logout());
    } catch (caught) {
      error = caught;
    }
    if (!error) {
      throw new Error('WASM AuthManager public Logout unexpectedly succeeded during expected 503');
    }
    const formatted = formatHarnessError(error);
    if (String(formatted.kind || formatted.message || formatted.string).indexOf('ServiceUnavailable') === -1 &&
        String(formatted.message || formatted.string).indexOf('503') === -1) {
      throw new Error('WASM AuthManager did not surface the expected Logout 503: ' + JSON.stringify(formatted));
    }
    if (!await withTimeout('is_authenticated after public logout 503', auth.is_authenticated())) {
      throw new Error('WASM AuthManager cleared local authentication after failed public Logout');
    }
    if (await withTimeout('get_token after public logout 503', auth.get_token()) !== config.authAccessToken) {
      throw new Error('WASM AuthManager changed the access token after failed public Logout');
    }
    await done({ ok: true, mode: config.mode, local_token_retained: true });
  } else {
  const before = messaging.get_hole_metrics_snapshot();
  report('metrics:before', before);
  await configureRuntime(messaging);
  if (typeof messaging.get_protocol_runtime_debug_snapshot === 'function') {
    const protocolDebug = await withTimeout(
      'get_protocol_runtime_debug_snapshot',
      messaging.get_protocol_runtime_debug_snapshot(),
    );
    report('protocol:debug', protocolDebug);
  }
  if (requireAuthorizationTtl) {
    const response = await withTimeout(
      'account_set_authorization_ttl_raw',
      messaging.account_set_authorization_ttl_raw(new Uint8Array([0x08, 30])),
    );
    const responseBytes = Array.from(response);
    if (responseBytes.length !== 2 || responseBytes[0] !== 0x08 || responseBytes[1] !== 0x01) {
      throw new Error('WASM authorization TTL did not return protobuf Bool=true: ' + JSON.stringify(responseBytes));
    }
    let rejectedLocally = false;
    try {
      await withTimeout(
        'account_set_authorization_ttl_raw zero',
        messaging.account_set_authorization_ttl_raw(new Uint8Array([0x08, 0])),
      );
    } catch {
      rejectedLocally = true;
    }
    if (!rejectedLocally) {
      throw new Error('WASM authorization TTL accepted zero days locally');
    }
    await done({ ok: true, mode: config.mode, response_bool: true, rejected_locally: true, progress });
  } else if (requireInitConnectionForbidden) {
    await requireApi403(
      'initConnection',
      () => withTimeout(
        'init_connection_raw',
        messaging.init_connection_raw(new Uint8Array([
          0x08, 0xa9, 0x46, 0x12, 0x09, 0x73, 0x64, 0x6b, 0x2d, 0x73,
          0x6d, 0x6f, 0x6b, 0x65, 0x52, 0x1d, 0x08, 0x01, 0x12, 0x0e,
          0x68, 0x65, 0x6c, 0x70, 0x2e, 0x67, 0x65, 0x74, 0x43, 0x6f,
          0x6e, 0x66, 0x69, 0x67, 0x18, 0xeb, 0xb0, 0xe4, 0xa7, 0xfc,
          0xff, 0xff, 0xff, 0xff, 0x01,
        ])),
      ),
    );
    await done({ ok: true, mode: config.mode, progress });
  } else if (requireCrossClientOnlineReceive) {
    report('receiver:connect:start');
    await withTimeout('receiver connect', messaging.connect());
    report('receiver:connect:done');
    report('dart_sender:start', { receiverUserId: config.receiverUserId });
    await withTimeout('dart online_send_only', requestHarnessJson('/__run_dart_online_send', { method: 'POST' }));
    report('dart_sender:done');
    for (let attempt = 0; attempt < 10 && !liveMessages.some((message) => messageContent(message) === config.expectedText); attempt += 1) {
      await withTimeout('receiver poll_updates attempt ' + attempt, messaging.poll_updates());
      report('receiver:poll_updates:done', { attempt, messageCount: liveMessages.length, updateEventCount: updateEvents.length });
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    const liveMessage = await waitForLiveMessage(liveMessages);
    if (!liveMessage) {
      throw new Error(
        'missing live message callback for text=' + config.expectedText +
          '; messages=' + JSON.stringify(liveMessages) +
          '; update_events=' + JSON.stringify(updateEvents)
      );
    }
    await done({
      ok: true,
      mode: config.mode,
      sender_user_id: config.senderUserId,
      receiver_user_id: config.receiverUserId,
      message_id: liveMessage.id || null,
      event_kind: 'message_listener',
      text: config.expectedText,
      live_message: liveMessage,
      update_events: updateEvents,
      progress,
    });
  } else if (requireE2eeQtsFailureMetrics) {
    const chatId = Number(config.e2eeChatId || 7002);
    const peerUserId = BigInt(config.e2eePeerUserId || config.senderUserId);
    report('e2ee:init:start', { chatId, peerUserId: String(peerUserId) });
    await withTimeout('e2ee_init_private_runtime', messaging.e2ee_init_private_runtime(
      BigInt(config.receiverUserId),
      'wasm-service-smoke-receiver-device',
      wasm.E2eePrivateStoreBackendType.Memory,
      null,
      null,
    ));
    await withTimeout('e2ee_attach_private_runtime_to_updates', messaging.e2ee_attach_private_runtime_to_updates());
    await withTimeout('e2ee_set_chat_peer_mapping', messaging.e2ee_set_chat_peer_mapping(chatId, peerUserId));
    report('e2ee:init:done');
    const e2eeBefore = messaging.get_e2ee_metrics_snapshot();
    let e2eeAfter = e2eeBefore;
    let syncFailed = false;
    for (let attempt = 0; attempt < 5; attempt += 1) {
      try {
        await withTimeout('get_message_history e2ee failure sync', messaging.get_message_history(20, String(config.senderUserId)));
      } catch (error) {
        syncFailed = true;
        report('e2ee:sync:error', { attempt, error: formatHarnessError(error) });
      }
      e2eeAfter = messaging.get_e2ee_metrics_snapshot();
      if (
        metricNumber(e2eeAfter, 'e2ee_sync_rollback_total') > metricNumber(e2eeBefore, 'e2ee_sync_rollback_total') &&
        metricNumber(e2eeAfter, 'decrypt_failure_total') > metricNumber(e2eeBefore, 'decrypt_failure_total')
      ) {
        break;
      }
    }
    if (metricNumber(e2eeAfter, 'e2ee_sync_batch_total') !== metricNumber(e2eeBefore, 'e2ee_sync_batch_total')) {
      throw new Error('WASM App-facing e2ee_sync_batch_total changed on failed batch: before=' + JSON.stringify(e2eeBefore) + ' after=' + JSON.stringify(e2eeAfter));
    }
    if (metricNumber(e2eeAfter, 'e2ee_sync_rollback_total') <= metricNumber(e2eeBefore, 'e2ee_sync_rollback_total')) {
      throw new Error('WASM App-facing e2ee_sync_rollback_total did not advance: before=' + JSON.stringify(e2eeBefore) + ' after=' + JSON.stringify(e2eeAfter));
    }
    if (metricNumber(e2eeAfter, 'decrypt_failure_total') <= metricNumber(e2eeBefore, 'decrypt_failure_total')) {
      throw new Error('WASM App-facing decrypt_failure_total did not advance: before=' + JSON.stringify(e2eeBefore) + ' after=' + JSON.stringify(e2eeAfter));
    }
    await done({
      ok: true,
      mode: config.mode,
      e2eeBefore,
      e2eeAfter,
      syncFailed,
      progress,
    });
  } else if (config.mode === 'moderation_501') {
    const channelId = BigInt(config.moderationChannelId || 7001);
    const channelAccessHash = BigInt(config.moderationChannelAccessHash || 1);
    const messageId = BigInt(config.moderationMessageId || 1);
    const peer = new wasm.PeerId(wasm.PeerType.Channel, channelId, channelAccessHash);
    await requireApi501(
      'channels.reportSpam',
      () => withTimeout('report_channel_spam', messaging.report_channel_spam(peer, BigInt(config.senderUserId), [messageId])),
    );
    await requireApi501(
      'channels.reportAntiSpamFalsePositive',
      () => withTimeout('report_channel_antispam_false_positive', messaging.report_channel_antispam_false_positive(peer, messageId)),
    );
    peer.free?.();
    await done({
      ok: true,
      mode: config.mode,
      channel_id: String(channelId),
      message_id: String(messageId),
      progress,
    });
  } else if (config.mode === 'app_send') {
    const senderAuth = new wasm.AuthManager(config.senderApiEndpoint);
    senderMessaging = new wasm.MessagingClient(config.senderApiEndpoint, senderAuth);
    report('sender:messaging:new:done');
    await configureSenderRuntime(senderMessaging);
    report('sender:send:start', { receiverUserId: config.receiverUserId });
    await withTimeout(
      'sender send_message',
      senderMessaging.send_message(config.expectedText, String(config.receiverUserId)),
    );
    report('sender:send:done');
    const received = await waitForScopedHistory(messaging, 'app_send:receiver');
    if (!received.recovered) {
      throw new Error('expected app-sent message not found in receiver history; returned=' + JSON.stringify(received.messages.map((message) => message.content)));
    }
    if (metricNumber(received.after, 'history_fetch_total') !== metricNumber(received.before, 'history_fetch_total')) {
      throw new Error('app_send receiver recovery should not call messages.getHistory: before=' + JSON.stringify(received.before) + ' after=' + JSON.stringify(received.after));
    }
    await done({
      ok: true,
      mode: config.mode,
      sender_user_id: config.senderUserId,
      receiver_user_id: config.receiverUserId,
      message_id: received.recovered.id,
      before: received.before,
      after: received.after,
      text: config.expectedText,
      progress,
    });
  } else if (config.mode === 'explicit_reconnect') {
    const first = await getScopedHistory(messaging, 'reconnect:first');
    if (!first.recovered) {
      throw new Error('expected message not found before reconnect; returned=' + JSON.stringify(first.messages.map((message) => message.content)));
    }
    if (metricNumber(first.after, 'hole_open_total') <= metricNumber(first.before, 'hole_open_total')) {
      throw new Error('first hole_open_total did not increase: before=' + JSON.stringify(first.before) + ' after=' + JSON.stringify(first.after));
    }
    if (metricNumber(first.after, 'hole_close_total') <= metricNumber(first.before, 'hole_close_total')) {
      throw new Error('first hole_close_total did not increase: before=' + JSON.stringify(first.before) + ' after=' + JSON.stringify(first.after));
    }
    report('reconnect:disconnect:start');
    await withTimeout('disconnect', messaging.disconnect());
    report('reconnect:disconnect:done');
    await configureRuntime(messaging);
    report('reconnect:connect:start');
    await withTimeout('connect', messaging.connect());
    report('reconnect:connect:done');
    const second = await getScopedHistory(messaging, 'reconnect:second');
    if (!second.recovered) {
      throw new Error('expected message not found after reconnect; returned=' + JSON.stringify(second.messages.map((message) => message.content)));
    }
    await done({
      ok: true,
      mode: config.mode,
      peer_id: config.senderUserId,
      first: {
        message_id: first.recovered.id,
        before: first.before,
        after: first.after,
      },
      second: {
        message_id: second.recovered.id,
        before: second.before,
        after: second.after,
      },
      text: config.expectedText,
      progress,
    });
  } else {
    const afterConfigure = messaging.get_hole_metrics_snapshot();
    report('metrics:afterConfigure', afterConfigure);
    report('history:start', { senderUserId: config.senderUserId });
    const messages = await withTimeout('get_message_history', messaging.get_message_history(20, String(config.senderUserId)));
    report('history:done', { count: Array.from(messages).length });
    const recovered = Array.from(messages).find((message) => message.content === config.expectedText);
    const after = messaging.get_hole_metrics_snapshot();
    report('metrics:after', after);
    if (config.mode === 'offline_difference_too_long_listener') {
      const recoveryKinds = await waitForTooLongRecoveryEvents(updateEvents);
      const hasHistoryInvalidated = updateEvents.some((event) =>
        event.kind === 'history_invalidated' &&
        eventPayload(event).reason === 'updates_too_long_rebuild'
      );
      const hasDatabaseRebuilt = updateEvents.some((event) => event.kind === 'database_rebuilt');
      const hasSyncCompleted = updateEvents.some((event) => event.kind === 'sync_completed');
      if (!hasHistoryInvalidated || !hasDatabaseRebuilt || !hasSyncCompleted) {
        throw new Error('missing tooLong recovery events: ' + JSON.stringify(updateEvents));
      }
      await done({
        ok: true,
        mode: config.mode,
        peer_id: config.senderUserId,
        before,
        afterConfigure,
        after,
        events: recoveryKinds,
        history_count: Array.from(messages).length,
        progress,
      });
    } else {
      if (!recovered) {
        throw new Error('expected message not found; returned=' + JSON.stringify(Array.from(messages).map((message) => message.content)));
      }
      if (metricNumber(after, 'hole_open_total') <= metricNumber(before, 'hole_open_total')) {
        throw new Error('hole_open_total did not increase: before=' + JSON.stringify(before) + ' after=' + JSON.stringify(after));
      }
      if (metricNumber(after, 'hole_close_total') <= metricNumber(before, 'hole_close_total')) {
        throw new Error('hole_close_total did not increase: before=' + JSON.stringify(before) + ' after=' + JSON.stringify(after));
      }
      if (metricNumber(after, 'history_fetch_total') !== metricNumber(before, 'history_fetch_total')) {
        throw new Error('difference recovery should not call messages.getHistory: before=' + JSON.stringify(before) + ' after=' + JSON.stringify(after));
      }
      await done({
        ok: true,
        peer_id: config.senderUserId,
        message_id: recovered.id,
        before,
        afterConfigure,
        after,
        text: config.expectedText,
        progress,
      });
    }
  }
  }
} catch (error) {
  report('error', { error: formatHarnessError(error) });
  await done({
    ok: false,
    error: formatHarnessError(error),
    progress,
  });
}
</script>
</body>
</html>`;

  let doneResolve;
  let doneReject;
  const donePromise = new Promise((resolve, reject) => {
    doneResolve = resolve;
    doneReject = reject;
  });
  const progress = [];

  const server = http.createServer(async (req, res) => {
    try {
      const requestUrl = new URL(req.url ?? '/', 'http://127.0.0.1');
      if (req.method === 'POST' && requestUrl.pathname === '/__harness_done') {
        let body = '';
        req.setEncoding('utf8');
        req.on('data', (chunk) => {
          body += chunk;
        });
        req.on('end', () => {
          try {
            const payload = JSON.parse(body || '{}');
            res.writeHead(200, { 'content-type': 'application/json' });
            res.end('{"ok":true}');
            doneResolve(payload);
          } catch (error) {
            doneReject(error);
            res.writeHead(400, { 'content-type': 'text/plain' });
            res.end(String(error));
          }
        });
        return;
      }
      if (req.method === 'POST' && requestUrl.pathname === '/__harness_progress') {
        let body = '';
        req.setEncoding('utf8');
        req.on('data', (chunk) => {
          body += chunk;
        });
        req.on('end', () => {
          try {
            progress.push(JSON.parse(body || '{}'));
          } catch (error) {
            progress.push({ step: '__parse_error__', detail: String(error), raw: body });
          }
          res.writeHead(200, { 'content-type': 'application/json' });
          res.end('{"ok":true}');
        });
        return;
      }
      if (req.method === 'POST' && requestUrl.pathname === '/__run_dart_online_send') {
        const dartBin = config.dartBin;
        const dartFfiLib = config.dartFfiLib;
        if (!dartBin || !dartFfiLib) {
          res.writeHead(500, { 'content-type': 'text/plain; charset=utf-8' });
          res.end('cross_client_online_receive requires DART_BIN and DART_FFI_LIB');
          return;
        }
        // SDK storage_path is a directory (not a .sqlite file): one private dir per client.
        const senderDbPath = path.join(
          process.env.TMPDIR || '/tmp',
          `mp-dart-online-sender-${Date.now()}-${Math.random().toString(16).slice(2)}`,
        );
        const receiverDbPath = `${senderDbPath}_receiver`;
        const childEnv = {
          ...process.env,
          MP_SDK_FFI_LIB_PATH: dartFfiLib,
          SMOKE_MODE: 'online_send_only',
          DART_API_ENDPOINT: config.dartSenderApiEndpoint || config.senderApiEndpoint,
          DART_SENDER_API_ENDPOINT: config.dartSenderApiEndpoint || config.senderApiEndpoint,
          APP_ID: String(config.appId),
          RECEIVER_PROTOCOL_USER_ID: String(config.receiverUserId),
          SENDER_PROTOCOL_USER_ID: String(config.senderUserId),
          RECEIVER_AUTH_JSON: config.receiverAuthJson,
          SENDER_AUTH_JSON: config.senderAuthJson,
          STORAGE_DIR: receiverDbPath,
          SENDER_STORAGE_DIR: senderDbPath,
          MESSAGE_TEXT: config.expectedText,
        };
        const child = spawn(dartBin, ['run', 'example/real_backend_difference_harness.dart'], {
          cwd: dartHarnessRoot,
          env: childEnv,
          stdio: ['ignore', 'pipe', 'pipe'],
        });
        let stdout = '';
        let stderr = '';
        child.stdout.setEncoding('utf8');
        child.stderr.setEncoding('utf8');
        child.stdout.on('data', (chunk) => {
          stdout += chunk;
        });
        child.stderr.on('data', (chunk) => {
          stderr += chunk;
        });
        const exitCode = await new Promise((resolve) => child.once('exit', resolve));
        await fs.rm(senderDbPath, { force: true, recursive: true }).catch(() => {});
        await fs.rm(receiverDbPath, { force: true, recursive: true }).catch(() => {});
        if (exitCode !== 0 || !stdout.includes('dart_real_backend_online_send_only_harness ok')) {
          res.writeHead(500, { 'content-type': 'application/json; charset=utf-8' });
          res.end(JSON.stringify({ ok: false, exitCode, stdout, stderr }));
          return;
        }
        res.writeHead(200, { 'content-type': 'application/json; charset=utf-8' });
        res.end(JSON.stringify({ ok: true, stdout, stderr }));
        return;
      }
      if (req.method !== 'GET') {
        res.writeHead(405).end();
        return;
      }
      if (requestUrl.pathname === '/' || requestUrl.pathname === '/index.html') {
        res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
        res.end(page);
        return;
      }
      const relativePath = decodeURIComponent(requestUrl.pathname.replace(/^\/+/, ''));
      const normalized = path.normalize(relativePath);
      if (normalized.startsWith('..') || path.isAbsolute(normalized)) {
        res.writeHead(403).end();
        return;
      }
      const filePath = path.join(root, normalized);
      if (!filePath.startsWith(root + path.sep)) {
        res.writeHead(403).end();
        return;
      }
      const data = await fs.readFile(filePath);
      res.writeHead(200, { 'content-type': contentTypeFor(filePath) });
      res.end(data);
    } catch (error) {
      res.writeHead(404, { 'content-type': 'text/plain; charset=utf-8' });
      res.end(String(error));
    }
  });

  await new Promise((resolve) => server.listen(Number.isInteger(config.harnessPort) && config.harnessPort > 0 ? config.harnessPort : 0, '127.0.0.1', resolve));
  const address = server.address();
  const port = typeof address === 'object' && address ? address.port : 0;
  return {
    url: `http://127.0.0.1:${port}/`,
    donePromise,
    progress: () => progress.slice(),
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

async function launchChrome(url, extraArgs = []) {
  const chrome = process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
  const userDataDir = await fs.mkdtemp(path.join(process.env.TMPDIR || '/tmp', 'mp-web-harness-chrome-'));
  const chromeArgs = [
    '--headless=new',
    '--disable-gpu',
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-networking',
    '--remote-debugging-port=0',
    `--user-data-dir=${userDataDir}`,
    ...extraArgs,
    url,
  ];
  const proc = spawn(chrome, chromeArgs, { stdio: ['ignore', 'pipe', 'pipe'] });
  let stderr = '';
  proc.stderr.setEncoding('utf8');
  proc.stderr.on('data', (chunk) => {
    stderr += chunk;
  });
  proc.stdout.resume();

  const devtoolsPath = path.join(userDataDir, 'DevToolsActivePort');
  for (let attempt = 0; attempt < 120; attempt += 1) {
    try {
      const content = await fs.readFile(devtoolsPath, 'utf8');
      const [port] = content.trim().split(/\s+/);
      if (port) {
        return {
          proc,
          userDataDir,
          jsonVersionUrl: `http://127.0.0.1:${port}/json/version`,
          stderr: () => stderr,
        };
      }
    } catch {
      if (proc.exitCode !== null) {
        throw new Error(`Chrome exited early with code ${proc.exitCode}: ${stderr}`);
      }
    }
    await sleep(100);
  }
  throw new Error(`timeout waiting for Chrome DevToolsActivePort: ${stderr}`);
}

async function closeBrowser(chromeInfo) {
  if (!chromeInfo) return;
  try {
    const version = await waitForHttpJson(chromeInfo.jsonVersionUrl, 1000);
    if (version.webSocketDebuggerUrl) {
      await fetchWithTimeout(
        String(version.webSocketDebuggerUrl).replace('ws://', 'http://').replace('/devtools/browser/', '/json/close/'),
        1000,
      );
    }
  } catch {
    chromeInfo.proc.kill('TERM');
  }
  await new Promise((resolve) => {
    if (chromeInfo.proc.exitCode !== null) {
      resolve();
      return;
    }
    chromeInfo.proc.once('exit', resolve);
    setTimeout(() => {
      if (chromeInfo.proc.exitCode === null) chromeInfo.proc.kill('SIGKILL');
      resolve();
    }, 2000);
  });
  await fs.rm(chromeInfo.userDataDir, { recursive: true, force: true }).catch(() => {});
}

async function main() {
  const hardTimeout = setTimeout(() => {
    console.error('Web/WASM harness hard timeout reached; forcing process exit');
    process.exit(124);
  }, timeoutMsFor('WASM_WEB_HARNESS_HARD_TIMEOUT_MS', 120000));
  hardTimeout.unref?.();

  const config = {
    apiEndpoint: envRequired('WASM_API_ENDPOINT'),
    authApiEndpoint: process.env.AUTH_API_ENDPOINT || envRequired('WASM_API_ENDPOINT'),
    authAccessToken: process.env.AUTH_ACCESS_TOKEN || '',
    harnessPort: Number.parseInt(process.env.WASM_HARNESS_PORT || '', 10),
    fetchDiagnostics: process.env.WASM_FETCH_DIAGNOSTICS === '1',
    senderApiEndpoint: process.env.WASM_SENDER_API_ENDPOINT || envRequired('WASM_API_ENDPOINT'),
    appId: envInt('APP_ID'),
    receiverUserId: envInt('RECEIVER_PROTOCOL_USER_ID'),
    senderUserId: envInt('SENDER_PROTOCOL_USER_ID'),
    receiverAuthJson: envRequired('RECEIVER_AUTH_JSON'),
    senderAuthJson: process.env.SENDER_AUTH_JSON || '',
    expectedText: envRequired('MESSAGE_TEXT'),
    mode: process.env.SMOKE_MODE || 'offline_difference',
    operationTimeoutMs: timeoutMsFor('WASM_WEB_HARNESS_OPERATION_TIMEOUT_MS', 30000),
    initTimeoutMs: timeoutMsFor(
      'WASM_WEB_HARNESS_INIT_TIMEOUT_MS',
      timeoutMsFor('WASM_WEB_HARNESS_OPERATION_TIMEOUT_MS', 30000),
    ),
    ptsTotalLimitOverride: Number.parseInt(process.env.MP_FFI_GET_DIFFERENCE_PTS_TOTAL_LIMIT || '', 10),
    e2eeChatId: Number.parseInt(process.env.E2EE_CHAT_ID || '', 10),
    e2eePeerUserId: Number.parseInt(process.env.E2EE_PEER_USER_ID || '', 10),
    moderationChannelId: Number.parseInt(process.env.MODERATION_CHANNEL_ID || '', 10),
    moderationChannelAccessHash: Number.parseInt(process.env.MODERATION_CHANNEL_ACCESS_HASH || '', 10),
    moderationMessageId: Number.parseInt(process.env.MODERATION_MESSAGE_ID || '', 10),
    dartBin: process.env.DART_BIN || '',
    dartFfiLib: process.env.DART_FFI_LIB || process.env.MP_SDK_FFI_LIB_PATH || '',
    dartSenderApiEndpoint: process.env.DART_SENDER_API_ENDPOINT || '',
  };

  const server = await createHarnessServer(config);
  let chromeInfo;
  try {
    chromeInfo = await launchChrome(server.url);
    const timeout = sleep(timeoutMsFor('WASM_WEB_HARNESS_TIMEOUT_MS', 90000)).then(() => {
      throw new Error(
        `timeout waiting for Web/WASM harness completion; progress=${JSON.stringify(server.progress())}; ` +
          `chrome_stderr=${chromeInfo.stderr()}`,
      );
    });
    const result = await Promise.race([server.donePromise, timeout]);
    if (!result.ok) {
      throw new Error(`${result.error || 'Web/WASM harness failed'}; progress=${JSON.stringify(result.progress || server.progress())}`);
    }
    if (result.mode === 'offline_difference_too_long_listener') {
      console.log(
        `wasm_real_backend_difference_too_long_listener_harness ok: peer_id=${result.peer_id} ` +
          `hole_open_total=${result.after.hole_open_total} ` +
          `hole_close_total=${result.after.hole_close_total} ` +
          `history_fetch_total=${result.after.history_fetch_total} ` +
          `events=${result.events.join(',')}`,
      );
      return;
    }
    if (result.mode === 'e2ee_qts_decrypt_failure_metrics') {
      console.log(
        `wasm_real_backend_e2ee_qts_decrypt_failure_metrics_harness ok: ` +
          `batch_before=${result.e2eeBefore.e2ee_sync_batch_total} ` +
          `batch_after=${result.e2eeAfter.e2ee_sync_batch_total} ` +
          `sync_returned_error=${result.syncFailed} ` +
          `rollback_before=${result.e2eeBefore.e2ee_sync_rollback_total} ` +
          `rollback_after=${result.e2eeAfter.e2ee_sync_rollback_total} ` +
          `decrypt_failure_before=${result.e2eeBefore.decrypt_failure_total} ` +
          `decrypt_failure_after=${result.e2eeAfter.decrypt_failure_total}`,
      );
      return;
    }
    if (result.mode === 'moderation_501') {
      console.log(
        `wasm_real_backend_moderation_501_harness ok: channel_id=${result.channel_id} ` +
          `message_id=${result.message_id}`,
      );
      return;
    }
    if (result.mode === 'authorization_ttl') {
      console.log(
        'wasm_real_backend_authorization_ttl_harness ok: ' +
        'authorization_ttl_days=30 response_bool=true ' +
        'authorization_ttl_days=0 rejected_locally=true',
      );
      return;
    }
    if (result.mode === 'init_connection_501') {
      console.log('wasm_real_backend_init_connection_403_harness ok');
      return;
    }
    if (result.mode === 'public_logout_success') {
      console.log('wasm_real_backend_public_logout_success_harness ok: local_token_cleared=true');
      return;
    }
    if (result.mode === 'public_logout_503') {
      console.log('wasm_real_backend_public_logout_503_harness ok: local_token_retained=true');
      return;
    }
    if (result.mode === 'explicit_reconnect') {
      console.log(
        `wasm_real_backend_explicit_reconnect_harness ok: peer_id=${result.peer_id} ` +
          `first_message_id=${result.first.message_id} ` +
          `second_message_id=${result.second.message_id} ` +
          `first_hole_open_total=${result.first.after.hole_open_total} ` +
          `first_hole_close_total=${result.first.after.hole_close_total} ` +
          `second_hole_open_total=${result.second.after.hole_open_total} ` +
          `second_hole_close_total=${result.second.after.hole_close_total} ` +
          `text=${result.text}`,
      );
      return;
    }
    if (result.mode === 'app_send') {
      console.log(
        `wasm_real_backend_app_send_harness ok: sender_id=${result.sender_user_id} ` +
          `receiver_id=${result.receiver_user_id} ` +
          `message_id=${result.message_id} ` +
          `hole_open_total=${result.after.hole_open_total} ` +
          `hole_close_total=${result.after.hole_close_total} ` +
          `history_fetch_total=${result.after.history_fetch_total} ` +
          `text=${result.text}`,
      );
      return;
    }
    if (result.mode === 'cross_client_online_receive') {
      console.log(
        `wasm_real_backend_cross_client_online_receive_harness ok: ` +
          `sender_id=${result.sender_user_id} ` +
          `receiver_id=${result.receiver_user_id} ` +
          `message_id=${result.message_id} ` +
          `event_kind=${result.event_kind} ` +
          `text=${result.text}`,
      );
      return;
    }
    console.log(
      `wasm_real_backend_difference_harness ok: peer_id=${result.peer_id} ` +
        `message_id=${result.message_id} ` +
        `hole_open_total=${result.after.hole_open_total} ` +
        `hole_hit_total=${result.after.hole_hit_total} ` +
        `hole_close_total=${result.after.hole_close_total} ` +
        `history_fetch_total=${result.after.history_fetch_total} ` +
        `text=${result.text}`,
    );
  } finally {
    clearTimeout(hardTimeout);
    await closeBrowser(chromeInfo).catch(() => {});
    await server.close().catch(() => {});
  }
}

export { launchChrome, closeBrowser };

if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  main().catch((error) => {
    console.error(error && error.stack ? error.stack : String(error));
    process.exit(1);
  });
}
