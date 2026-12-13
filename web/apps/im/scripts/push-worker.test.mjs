import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

const source = await readFile(new URL('../public/im-push-worker.js', import.meta.url), 'utf8');
const version = '0f713119-8f5a-4699-b818-2b14554f5716';
const conversation = `conv_${'a'.repeat(64)}`;

/** Media requests keep the original same-origin page scope after notification routes are split. */
test('should serve media metadata to the originating IM document and deny other documents', async () => {
  const handlers = new Map();
  const origin = 'https://im.example.test';
  let requested = 0;
  let owner = `${origin}/im/c/${conversation}`;
  const self = {
    location: { origin }, addEventListener: (type, handler) => handlers.set(type, handler),
    clients: {
      get: async () => ({
        type: 'window', url: owner,
        postMessage(_message, [reply]) {
          requested += 1;
          reply.postMessage({ size: 4, mime: 'audio/wav' });
          reply.close();
        },
      }),
    },
  };
  runInNewContext(source, { self, URL, Headers, Response, MessageChannel, setTimeout, clearTimeout });
  /** Sends a HEAD request as the window that owns the content reader. */
  function metadata() {
    let response;
    handlers.get('fetch')({
      clientId: 'media-window',
      request: new Request(`${origin}/im/media/${version}`, { method: 'HEAD' }),
      respondWith: (value) => { response = value; },
    });
    return response;
  }
  const accepted = await metadata();
  assert.equal(accepted.status, 200);
  assert.equal(accepted.headers.get('content-length'), '4');
  assert.equal(accepted.headers.get('accept-ranges'), 'bytes');
  owner = `${origin}/`;
  assert.equal((await metadata()).status, 200);
  owner = `${origin}/login`;
  assert.equal((await metadata()).status, 200);
  owner = `${origin}/account`;
  assert.equal((await metadata()).status, 404);
  owner = 'https://different.example/im/';
  assert.equal((await metadata()).status, 404);
  assert.equal(requested, 3);
});

/** Exercises the emitted worker with an armed binding and no open IM page. */
test('should display only the opted-in push and open its scoped application address', async () => {
  const handlers = new Map();
  const shown = [];
  const opened = [];
  let binding = { version, expiresAt: Date.now() + 60_000 };
  const self = {
    location: { origin: 'http://127.0.0.1:4173' },
    addEventListener: (type, handler) => handlers.set(type, handler),
    registration: { showNotification: async (...args) => { shown.push(args); } },
    clients: { matchAll: async () => [], openWindow: async (url) => { opened.push(url); } },
  };
  runInNewContext(source, { self, URL,
    caches: { match: async () => binding ? Response.json(binding) : undefined },
  });
  const dispatch = async (type, fields) => {
    const work = [];
    handlers.get(type)({ ...fields, waitUntil: (value) => work.push(value) });
    await Promise.all(work);
  };
  const payload = { version, conversationLink: conversation, sequence: '9007199254740993' };
  await dispatch('push', { data: { json: () => ({ ...payload, version: 'a9440469-518e-40b1-9235-b24dc6978e6f' }) } });
  assert.equal(shown.length, 0);
  await dispatch('push', { data: { json: () => ({ ...payload, conversationLink: 'https://other.example/path' }) } });
  assert.equal(shown.length, 0);
  await dispatch('push', { data: { json: () => ({ ...payload, body: 'must never show' }) } });
  assert.equal(shown.length, 1);
  const [title, options] = shown[0];
  assert.equal(title, '你有一条新消息');
  assert.equal(options.body, undefined);
  assert.equal(options.data.sequence, payload.sequence);
  await dispatch('notificationclick', { notification: { ...options, close() {} } });
  assert.equal(opened[0], `http://127.0.0.1:4173/im/c/${conversation}#message=${payload.sequence}`);
  binding = null;
  await dispatch('notificationclick', { notification: { ...options, close() {} } });
  assert.equal(opened.length, 1);
});

/** Keeps an existing recognized IM window and its workspace alive when routing a valid click. */
test('should focus an existing IM tab and send the same scoped address without opening a second tab', async () => {
  const handlers = new Map();
  const followed = [];
  const origin = 'https://im.example.test';
  const target = {
    url: `${origin}/im`,
    async focus() { followed.push('focused'); },
    postMessage({ type, path }, [reply]) {
      followed.push(type, path);
      reply.postMessage('mp-im-push-open-received');
      reply.close();
    },
    navigate: async () => assert.fail('An acknowledged click preserves the active document'),
  };
  const self = {
    location: { origin },
    addEventListener: (type, handler) => handlers.set(type, handler),
    clients: {
      matchAll: async () => [
        { url: 'https://different.example/im' }, { url: `${origin}/account` },
        { url: `${origin}/`, async focus() { followed.push('shared homepage focused'); } },
        target,
      ],
      openWindow: async () => assert.fail('Do not open a second application window'),
    },
  };
  runInNewContext(source, { self, URL, MessageChannel, setTimeout, clearTimeout,
    caches: { match: async () => Response.json({ version, expiresAt: Date.now() + 60_000 }) },
  });
  const work = [];
  handlers.get('notificationclick')({
    notification: { close() {}, data: { version, conversationLink: conversation, sequence: '3' } },
    waitUntil: (value) => work.push(value),
  });
  await Promise.all(work);
  assert.deepEqual(followed, ['focused', 'mp-im-push-open', `/im/c/${conversation}#message=3`]);
});

test('should open the scoped IM route without navigating an unacknowledging shared homepage', async () => {
  const handlers = new Map();
  const origin = 'https://im.example.test';
  const routed = [];
  const homepage = {
    url: `${origin}/`,
    async focus() { routed.push('homepage focused'); },
    postMessage() {},
    async navigate(address) { routed.push(['homepage navigated', address]); return homepage; },
  };
  const self = {
    location: { origin }, addEventListener: (type, handler) => handlers.set(type, handler),
    clients: { matchAll: async () => [homepage], openWindow: async (url) => routed.push(['new IM tab', url]) },
  };
  runInNewContext(source, { self, URL, MessageChannel, setTimeout, clearTimeout,
    caches: { match: async () => Response.json({ version, expiresAt: Date.now() + 60_000 }) },
  });
  let work;
  handlers.get('notificationclick')({
    notification: { close() {}, data: { version, conversationLink: conversation, sequence: '3' } },
    waitUntil: (value) => { work = value; },
  });
  await work;
  assert.deepEqual(routed, [['new IM tab', `${origin}/im/c/${conversation}#message=3`]]);
});

test('should focus the shared login route after the IM page acknowledges the notification', async () => {
  const handlers = new Map();
  const origin = 'https://im.example.test';
  const followed = [];
  const login = {
    url: `${origin}/login`,
    async focus() { followed.push('focused'); },
    postMessage({ path }, [reply]) {
      followed.push(path);
      reply.postMessage('mp-im-push-open-received');
      reply.close();
    },
    async navigate() { followed.push('navigated'); },
  };
  const self = {
    location: { origin }, addEventListener: (type, handler) => handlers.set(type, handler),
    clients: { matchAll: async () => [login], openWindow: async () => followed.push('new window') },
  };
  runInNewContext(source, { self, URL, MessageChannel, setTimeout, clearTimeout,
    caches: { match: async () => Response.json({ version, expiresAt: Date.now() + 60_000 }) },
  });
  let work;
  handlers.get('notificationclick')({
    notification: { close() {}, data: { version, conversationLink: conversation, sequence: '3' } },
    waitUntil: (value) => { work = value; },
  });
  await work;
  assert.deepEqual(followed, [`/im/c/${conversation}#message=3`, 'focused']);
});

test('should navigate the existing IM tab when no running workspace acknowledges a notification click', async () => {
  const handlers = new Map();
  const origin = 'https://im.example.test';
  const navigated = [];
  const tab = {
    id: 'running-im', type: 'window', url: `${origin}/im`,
    async focus() {},
    postMessage() {},
    async navigate(address) { navigated.push(address); return tab; },
  };
  const self = {
    location: { origin }, addEventListener: (type, handler) => handlers.set(type, handler),
    clients: { matchAll: async () => [tab], get: async (id) => { assert.equal(id, tab.id); return tab; },
      openWindow: async () => assert.fail('Existing window can navigate') },
  };
  runInNewContext(source, { self, URL, MessageChannel, setTimeout, clearTimeout,
    caches: { match: async () => Response.json({ version, expiresAt: Date.now() + 60_000 }) },
  });
  let work;
  handlers.get('notificationclick')({
    notification: { close() {}, data: { version, conversationLink: conversation, sequence: '9007199254740993' } },
    waitUntil: (value) => { work = value; },
  });
  await work;
  assert.deepEqual(navigated, [`${origin}/im/c/${conversation}#message=9007199254740993`]);
});

test('should open a new IM tab if the chosen window leaves IM while a notification click waits', async () => {
  const handlers = new Map();
  const origin = 'https://im.example.test';
  const target = `${origin}/im/c/${conversation}#message=3`;
  const routed = [];
  let liveClient;
  const imClient = {
    id: 'shared-browser-tab', type: 'window', url: `${origin}/im`,
    async focus() { return imClient; },
    postMessage() {
      liveClient = { ...imClient, url: `${origin}/account` };
    },
    async navigate(url) { routed.push(['replaced the existing tab', url]); return imClient; },
  };
  liveClient = imClient;
  const self = {
    location: { origin }, addEventListener: (type, handler) => handlers.set(type, handler),
    clients: {
      matchAll: async () => [imClient],
      async get(id) { assert.equal(id, imClient.id); return liveClient; },
      async openWindow(url) { routed.push(['opened a new IM tab', url]); },
    },
  };
  runInNewContext(source, { self, URL, MessageChannel, setTimeout, clearTimeout,
    caches: { match: async () => Response.json({ version, expiresAt: Date.now() + 60_000 }) },
  });
  let work;
  handlers.get('notificationclick')({
    notification: { close() {}, data: { version, conversationLink: conversation, sequence: '3' } },
    waitUntil: (value) => { work = value; },
  });
  await work;
  assert.deepEqual(routed, [['opened a new IM tab', target]]);
  assert.equal(liveClient.url, `${origin}/account`);
});

/** A definitive decline is different from silence even if the Worker still sees an armed version. */
test('should stop routing when the IM page declines the delivered subscription version', async () => {
  const handlers = new Map();
  const origin = 'https://im.example.test';
  const delivered = [];
  const tab = {
    url: `${origin}/im`,
    async focus() {},
    postMessage({ type, path, version: deliveredVersion }, [reply]) {
      delivered.push([type, path, deliveredVersion]);
      reply.postMessage('mp-im-push-open-declined');
      reply.close();
    },
    navigate: async () => { delivered.push('navigated'); },
  };
  const self = {
    location: { origin }, addEventListener: (type, handler) => handlers.set(type, handler),
    clients: { matchAll: async () => [tab], openWindow: async () => { delivered.push('opened'); } },
  };
  runInNewContext(source, { self, URL, MessageChannel, setTimeout, clearTimeout,
    caches: { match: async () => Response.json({ version, expiresAt: Date.now() + 60_000 }) },
  });
  let work;
  handlers.get('notificationclick')({
    notification: { close() {}, data: { version, conversationLink: conversation, sequence: '3' } },
    waitUntil: (value) => { work = value; },
  });
  await work;
  assert.deepEqual(delivered, [['mp-im-push-open', `/im/c/${conversation}#message=3`, version]]);
});

test('should suppress a clicked notification if a later subscription takes over during window focus', { timeout: 3000 }, async () => {
  const handlers = new Map();
  const origin = 'https://im.example.test';
  const routed = [];
  let binding = { version, expiresAt: Date.now() + 60_000 };
  let reportFocus;
  let finishFocus;
  const focused = new Promise((resolve) => { reportFocus = resolve; });
  const deferred = new Promise((resolve) => { finishFocus = resolve; });
  const tab = { url: `${origin}/im`, async focus() { reportFocus(); await deferred; },
    postMessage: (notification) => routed.push(notification) };
  const self = {
    location: { origin }, addEventListener: (type, handler) => handlers.set(type, handler),
    clients: { matchAll: async () => [tab], openWindow: async (address) => routed.push(address) },
  };
  runInNewContext(source, { self, URL, caches: { match: async () => Response.json(binding) } });
  let work;
  handlers.get('notificationclick')({
    notification: { close() {}, data: { version, conversationLink: conversation, sequence: '3' } },
    waitUntil: (value) => { work = value; },
  });
  await focused;
  binding = { ...binding, version: 'a9440469-518e-40b1-9235-b24dc6978e6f' };
  finishFocus();
  await work;
  assert.deepEqual(routed, []);
});

test('should skip navigation when the subscription changes while the workspace has not acknowledged the click', async () => {
  const handlers = new Map();
  const origin = 'https://im.example.test';
  let binding = { version, expiresAt: Date.now() + 60_000 };
  const tab = {
    url: `${origin}/im`,
    async focus() {},
    postMessage() { binding = { ...binding, expiresAt: 0 }; },
    navigate: async () => assert.fail('Do not navigate after the previous binding expires'),
  };
  const self = {
    location: { origin }, addEventListener: (type, handler) => handlers.set(type, handler),
    clients: { matchAll: async () => [tab], openWindow: async () => assert.fail('Do not open another window after expiry') },
  };
  runInNewContext(source, { self, URL, MessageChannel, setTimeout, clearTimeout,
    caches: { match: async () => Response.json(binding) },
  });
  let work;
  handlers.get('notificationclick')({
    notification: { close() {}, data: { version, conversationLink: conversation, sequence: '3' } },
    waitUntil: (value) => { work = value; },
  });
  await work;
  assert.equal(binding.expiresAt, 0);
});

test('should skip opening a new tab when the subscription expires during window discovery', async () => {
  const handlers = new Map();
  let binding = { version, expiresAt: Date.now() + 60_000 };
  const self = {
    location: { origin: 'https://im.example.test' }, addEventListener: (type, handler) => handlers.set(type, handler),
    clients: {
      async matchAll() { binding = { ...binding, expiresAt: 0 }; return []; },
      openWindow: async () => assert.fail('An expired push version must never open another tab'),
    },
  };
  runInNewContext(source, { self, URL, caches: { match: async () => Response.json(binding) } });
  let work;
  handlers.get('notificationclick')({
    notification: { close() {}, data: { version, conversationLink: conversation, sequence: '3' } },
    waitUntil: (value) => { work = value; },
  });
  await work;
});

test('should close only stale notifications if the subscription changes during display', { timeout: 3000 }, async () => {
  const handlers = new Map();
  const replacement = 'a9440469-518e-40b1-9235-b24dc6978e6f';
  let binding = { version, expiresAt: Date.now() + 60_000 };
  const closed = [];
  const notifications = [version, replacement].map((id) => ({ tag: `im-push:${id}`, close: () => closed.push(id) }));
  let reportDisplay;
  let finishDisplay;
  const displayStarted = new Promise((resolve) => { reportDisplay = resolve; });
  const display = new Promise((resolve) => { finishDisplay = resolve; });
  const self = {
    location: { origin: 'https://im.example.test' }, addEventListener: (type, handler) => handlers.set(type, handler),
    registration: {
      async showNotification() { reportDisplay(); await display; },
      getNotifications: async ({ tag }) => {
        assert.equal(tag, `im-push:${version}`);
        return notifications;
      },
    },
  };
  runInNewContext(source, { self, URL, caches: { match: async () => Response.json(binding) } });
  let work;
  handlers.get('push')({
    data: { json: () => ({ version, conversationLink: conversation, sequence: '3' }) },
    waitUntil: (value) => { work = value; },
  });
  await displayStarted;
  binding = { ...binding, version: replacement };
  finishDisplay();
  await work;
  assert.deepEqual(closed, [version]);
});
