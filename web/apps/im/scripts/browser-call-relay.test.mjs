import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';
import { launchTestBrowser } from './browser-test-engine.mjs';
import { withLoopbackTurn } from './local-turn-runtime.mjs';
import { createObservedCallMedia } from './browser-call-media-fixture.mjs';


test('should restore and renew call signaling in the browser while offline mailbox recovery is delayed', { timeout: 25_000 }, async (t) => {
  const server = await createServer({
    configFile: fileURLToPath(new URL('../vite.config.ts', import.meta.url)),
    server: { host: '127.0.0.1', port: 0 },
  });
  let browser;
  try {
    await server.listen();
    browser = await launchTestBrowser();
    const page = await browser.newPage();
    await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/`);
    const observed = await page.evaluate(async () => {
      const { BrowserCallLink } = await import('/src/sdk/browserCallLink.ts');
      const streams = [];
      const registrations = [];
      const received = [];
      let pulls = 0;
      let batchReads = 0;
      let acknowledgements = 0;
      let freedBatches = 0;
      let beginPull;
      let returnBatch;
      let endpointRenewed;
      let onTerminal;
      const pulling = new Promise((resolve) => { beginPull = resolve; });
      const renewed = new Promise((resolve) => { endpointRenewed = resolve; });
      const terminalReceived = new Promise((resolve) => { onTerminal = resolve; });
      const batch = {
        items: [{ itemId: 'late-terminal' }],
        async readCallEvent() { batchReads++; return { kind: 'terminal', callId: 'old-link', state: 'ended' }; },
        async acknowledge() { acknowledgements++; },
        free() { freedBatches++; },
      };
      const link = new BrowserCallLink({
        async subscribe() {
          const state = { freed: 0 };
          streams.push(state);
          return {
            recv: () => new Promise((resolve, reject) => { state.deliver = resolve; state.drop = reject; }),
            close: () => state.drop(new Error('Closed')),
            free() { state.freed++; },
          };
        },
        async register() {
          const state = { freed: 0, unregistered: 0 };
          registrations.push(state);
          const first = registrations.length === 1;
          if (!first) endpointRenewed();
          return {
            endpointId: String(registrations.length), expiresAt: String(Date.now() + (first ? 10_000 : 60_000)),
            async unregister() { state.unregistered++; return true; },
            free() { state.freed++; },
          };
        },
        pull() {
          pulls++;
          return new Promise((resolve) => { returnBatch = resolve; beginPull(); });
        },
        async onEvent(event) { received.push(event); onTerminal(); return true; },
        onError() {},
      });
      const started = link.start();
      await pulling;
      try {
        streams[0].drop(new Error('The online stream disconnected'));
        await renewed;
        streams[1].deliver({ kind: 'terminal', callId: 'recovered-call', state: 'ended' });
        await terminalReceived;
      } finally {
        await link.close();
        returnBatch(batch);
        await started;
      }
      return {
        received, pulls, batchReads, acknowledgements, freedBatches, streamsFreed: streams.map(({ freed }) => freed), registrations,
      };
    });
    assert.deepEqual(observed, {
      received: [{ kind: 'terminal', callId: 'recovered-call', state: 'ended' }],
      pulls: 1, batchReads: 0, acknowledgements: 0, freedBatches: 1, streamsFreed: [1, 1],
      registrations: [{ freed: 1, unregistered: 0 }, { freed: 1, unregistered: 1 }],
    });
    t.diagnostic(JSON.stringify({ browser: browser.version(), ...observed }));
  } finally { await browser?.close(); await server.close(); }
});

test('should send browser audio and video through the selected TURN relay pair and stop the media at hangup', { timeout: 40000 }, async (t) => {
  await withLoopbackTurn(async (grant) => {
    const server = await createServer({ configFile: fileURLToPath(new URL('../vite.config.ts', import.meta.url)), server: { host: '127.0.0.1', port: 0 } });
    let browser;
    try {
      await server.listen();
      browser = await launchTestBrowser();
      const page = await browser.newPage();
      await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/`);
      const signaling = await page.evaluate(async (turnGrant) => {
        const { BrowserRelayMedia } = await import('/src/sdk/browserRelayMedia.ts');
        const NativePeer = RTCPeerConnection;
        const peers = [];
        window.RTCPeerConnection = new Proxy(NativePeer, {
          construct(Target, values) { const peer = new Target(...values); peers.push(peer); return peer; },
        });
        const canvas = document.createElement('canvas');
        canvas.width = 64; canvas.height = 64;
        const draw = canvas.getContext('2d');
        const video = canvas.captureStream(10);
        let index = 0;
        const timer = setInterval(() => { draw.fillStyle = (++index % 2) ? '#398073' : '#af3c2a'; draw.fillRect(0, 0, 64, 64); }, 100);
        const audio = new AudioContext();
        const oscillator = audio.createOscillator();
        const destination = audio.createMediaStreamDestination();
        oscillator.connect(destination);
        oscillator.start();
        const stream = new MediaStream([...video.getTracks(), ...destination.stream.getTracks()]);
        const remoteKinds = [];
        const candidates = [];
        const errors = [];
        let receiveFirstCandidate;
        const firstCandidate = new Promise((resolve) => { receiveFirstCandidate = resolve; });
        const relay = async (to, candidate) => {
          candidates.push(candidate.candidate);
          try {
            await to.addRemoteCandidate(candidate);
            if (to === receiver) receiveFirstCandidate(true);
          } catch (error) {
            errors.push(error.name);
          }
        };
        const sender = new BrowserRelayMedia(turnGrant, { onCandidate: (candidate) => { void relay(receiver, candidate); }, onTrack() {} });
        const receiver = new BrowserRelayMedia(turnGrant, { onCandidate: (candidate) => { void relay(sender, candidate); }, onTrack: (track) => remoteKinds.push(track.kind) });
        const offer = await sender.createOffer(stream);
        const earlyCandidate = await Promise.race([firstCandidate, new Promise((resolve) => setTimeout(() => resolve(false), 5000))]);
        const directCandidate = 'candidate:1 1 udp 2122260223 192.0.2.1 5000 typ host';
        const directTrickleError = await receiver.addRemoteCandidate({ candidate: directCandidate, sdpMid: '0' })
          .then(() => null, (error) => error.message);
        const directSdpError = await receiver.acceptOffer(`${offer}a=${directCandidate}\r\n`)
          .then(() => null, (error) => error.message);
        let invalidGrantError = null;
        try {
          new BrowserRelayMedia({ ...turnGrant, expiresAt: Date.now() - 1 }, { onCandidate() {}, onTrack() {} }).close();
        } catch (error) {
          invalidGrantError = error.message;
        }
        await sender.applyAnswer(await receiver.acceptOffer(offer));
        window.relayFixture = { sender, receiver, peers, remoteKinds, candidates, errors, timer, stream, audio };
        const startAudio = document.createElement('button');
        startAudio.textContent = 'Start fixture audio';
        startAudio.addEventListener('click', () => { void audio.resume(); });
        document.body.append(startAudio);
        return { earlyCandidate, directTrickleError, directSdpError, invalidGrantError };
      }, grant);
      assert.deepEqual(signaling, { earlyCandidate: true, directTrickleError: 'A TURN relay candidate is required',
        directSdpError: 'A valid TURN relay description is required', invalidGrantError: 'A valid TURN grant is required' });
      await page.getByRole('button', { name: 'Start fixture audio' }).click();
      const received = await waitForMedia(page);
      assert.ok(received.audio > 0 && received.video > 0);
      const result = await page.evaluate(async () => {
        const { sender, receiver, peers, remoteKinds, candidates, timer, stream, audio } = window.relayFixture;
        const selected = [];
        for (const peer of peers) {
          const stats = await peer.getStats();
          const transport = [...stats.values()].find((report) => report.type === 'transport' && report.selectedCandidatePairId);
          if (!transport) {
            const observed = [...stats.values()].map(({ type, state, nominated }) => [type, state, nominated]);
            throw new Error(`Missing selected transport (${peer.connectionState}): ${JSON.stringify(observed)}`);
          }
          const pair = stats.get(transport.selectedCandidatePairId);
          selected.push([stats.get(pair.localCandidateId).candidateType, stats.get(pair.remoteCandidateId).candidateType]);
        }
        sender.close(); receiver.close(); clearInterval(timer); await audio.close();
        return { selected, remoteKinds: remoteKinds.sort(), candidatesOnlyRelay: candidates.length >= 2
          && candidates.every((candidate) => candidate.includes(' typ relay')), ended: stream.getTracks().every((track) => track.readyState === 'ended'),
          socketsClosed: peers.every((peer) => peer.connectionState === 'closed') };
      });
      assert.deepEqual(result, { selected: [['relay', 'relay'], ['relay', 'relay']], remoteKinds: ['audio', 'video'],
        candidatesOnlyRelay: true, ended: true, socketsClosed: true });
      t.diagnostic(JSON.stringify({ ...result, received, signaling, browser: browser.version() }));
    } finally { await browser?.close(); await server.close(); }
  });
});

test('should release Chromium camera and microphone tracks when a call ends before attachment', { timeout: 30000 }, async (t) => {
  const server = await createServer({ configFile: fileURLToPath(new URL('../vite.config.ts', import.meta.url)), server: { host: '127.0.0.1', port: 0 } });
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await launchTestBrowser({ engine: 'chromium', chromiumArgs: ['--use-fake-device-for-media-stream'] });
    const context = await browser.newContext();
    await context.grantPermissions(['camera', 'microphone'], { origin });
    const page = await context.newPage();
    await page.goto(origin);
    const states = await page.evaluate(async () => {
      const { BrowserRelayMedia } = await import('/src/sdk/browserRelayMedia.ts');
      const grant = { turnUrls: ['turn:127.0.0.1:3478'], turnUsername: 'fixture', turnCredential: 'test-only', expiresAt: Date.now() + 60_000 };
      const queued = new BrowserRelayMedia(grant, { onCandidate() {}, onTrack() {} });
      const ended = new BrowserRelayMedia(grant, { onCandidate() {}, onTrack() {} });
      const acquired = [];
      const result = [];
      const capture = async () => {
        const stream = await navigator.mediaDevices.getUserMedia({ audio: true, video: true });
        acquired.push(stream);
        return stream;
      };
      const trackStates = (stream) => Object.fromEntries(stream.getTracks().map((track) => [track.kind, track.readyState]));
      try {
        const first = await capture();
        const beforeOffer = trackStates(first);
        const offer = queued.createOffer(first);
        queued.close();
        const offerError = await offer.then(() => null, (error) => error.message);
        result.push({ before: beforeOffer, after: trackStates(first), error: offerError });

        const pending = capture();
        ended.close();
        const late = await pending;
        const beforeAnswer = trackStates(late);
        const answerError = await ended.acceptOffer('v=0\r\n', late).then(() => null, (error) => error.message);
        result.push({ before: beforeAnswer, after: trackStates(late), error: answerError });
        return result;
      } finally {
        queued.close(); ended.close();
        for (const stream of acquired) for (const track of stream.getTracks()) track.stop();
      }
    });
    const expected = { before: { audio: 'live', video: 'live' }, after: { audio: 'ended', video: 'ended' }, error: 'The browser call is closed' };
    assert.deepEqual(states, [expected, expected]);
    t.diagnostic(JSON.stringify({ browser: browser.version(), mediaDevices: 'synthetic Chromium camera and microphone', states }));
  } finally { await browser?.close(); await server.close(); }
});

test('should negotiate real relay media through the device-scoped call controller', { timeout: 40000 }, async (t) => {
  await withLoopbackTurn(async (grant) => {
    const server = await createServer({ configFile: fileURLToPath(new URL('../vite.config.ts', import.meta.url)), server: { host: '127.0.0.1', port: 0 } });
    let browser;
    try {
      await server.listen();
      browser = await launchTestBrowser();
      const page = await browser.newPage();
      await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/`);
      await page.evaluate(async (turnGrant) => {
        const { BrowserCallAccessOwner } = await import('/src/sdk/browserCallAccess.ts');
        const NativePeer = RTCPeerConnection;
        const peers = [];
        window.RTCPeerConnection = new Proxy(NativePeer, {
          construct(Target, values) { const peer = new Target(...values); peers.push(peer); return peer; },
        });
        const canvas = document.createElement('canvas');
        canvas.width = 64; canvas.height = 64;
        const context = canvas.getContext('2d');
        const video = canvas.captureStream(10);
        const timer = setInterval(() => { context.fillStyle = '#398073'; context.fillRect(0, 0, 64, 64); }, 100);
        const audio = new AudioContext();
        const oscillator = audio.createOscillator();
        const destination = audio.createMediaStreamDestination();
        oscillator.connect(destination);
        oscillator.start();
        const stream = new MediaStream([...video.getTracks(), ...destination.stream.getTracks()]);
        const remoteKinds = [];
        const errors = [];
        const kinds = [];
        const encode = (value) => new TextEncoder().encode(JSON.stringify(value));
        // A key held by this fixture only. The controller always calls the injected device cipher.
        const key = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, false, ['encrypt', 'decrypt']);
        const cipher = {
          async seal(payload, scope) {
            const iv = crypto.getRandomValues(new Uint8Array(12));
            const sealed = new Uint8Array(await crypto.subtle.encrypt(
              { name: 'AES-GCM', iv, additionalData: encode([scope, payload.kind]) }, key, encode(payload),
            ));
            const bytes = new Uint8Array(iv.length + sealed.length);
            bytes.set(iv);
            bytes.set(sealed, iv.length);
            return bytes;
          },
          async open(bytes, scope, kind) {
            const result = await crypto.subtle.decrypt(
              { name: 'AES-GCM', iv: bytes.slice(0, 12), additionalData: encode([scope, kind]) }, key, bytes.slice(12),
            );
            return JSON.parse(new TextDecoder().decode(result));
          },
        };
        const from = { appId: '7', accountId: '9007199254740993', deviceId: '9007199254740995' };
        const to = { appId: '7', accountId: '9007199254740994', deviceId: '9007199254740996' };
        const callId = crypto.randomUUID();
        let offer;
        let freed = 0;
        const event = (sender, target, kind, bytes) => {
          kinds.push(kind);
          return { kind: 'signal', callId, appId: sender.appId, senderAccountId: sender.accountId,
            senderDeviceId: sender.deviceId, targetAccountId: target.accountId, targetDeviceId: target.deviceId,
            signalType: kind, encryptedSignal: bytes, createdAt: String(Date.now()) };
        };
        const owner = (local, remote, wire) => new BrowserCallAccessOwner({
          scope: { appId: local.appId, userId: local.accountId, deviceRef: 'dev_' + local.deviceId },
          getGrant: async () => turnGrant,
          async open(id, account, device) {
            if (id !== callId || account !== remote.accountId || device !== remote.deviceId) throw new Error('Incorrect call coordinates');
            return wire;
          },
        }, cipher);
        const senderAccess = owner(from, to, {
          async invite(bytes) { offer = event(from, to, 'offer', bytes); return 'relay'; },
          async sendIce(bytes) { await receiver.receive(event(from, to, 'ice', bytes)); return 'relay'; },
          async hangup() { await receiver.receive({ kind: 'terminal', callId, state: 'ended' }); },
          free() { freed++; },
        });
        const receiverAccess = owner(to, from, {
          async answer(bytes) { await sender.receive(event(to, from, 'answer', bytes)); },
          async sendIce(bytes) { await sender.receive(event(to, from, 'ice', bytes)); return 'relay'; },
          free() { freed++; },
        });
        const onError = (error) => errors.push(error.name);
        const sender = await senderAccess.openCall(callId, to, { onTrack() {}, onError });
        const receiver = await receiverAccess.openCall(callId, from, { onTrack: (track) => remoteKinds.push(track.kind), onError });
        window.relayFixture = { peers, remoteKinds, errors };
        window.finishRelayCall = async () => {
          const selected = await Promise.all(peers.map(async (peer) => {
            const stats = await peer.getStats();
            const transport = [...stats.values()].find((report) => report.type === 'transport' && report.selectedCandidatePairId);
            const pair = stats.get(transport?.selectedCandidatePairId);
            return [stats.get(pair?.localCandidateId)?.candidateType, stats.get(pair?.remoteCandidateId)?.candidateType];
          }));
          await sender.hangup();
          await Promise.all([senderAccess.close(), receiverAccess.close()]);
          clearInterval(timer);
          await audio.close();
          return { kinds, selected, freed, tracksEnded: stream.getTracks().every((track) => track.readyState === 'ended'),
            socketsClosed: peers.every((peer) => peer.connectionState === 'closed') };
        };
        const start = document.createElement('button');
        start.textContent = 'Start encrypted fixture call';
        start.onclick = async () => {
          try {
            await audio.resume();
            await sender.invite(async () => stream);
            await receiver.accept(offer, async () => new MediaStream());
          } catch (error) { errors.push(error.message); }
        };
        document.body.append(start);
      }, grant);
      await page.getByRole('button', { name: 'Start encrypted fixture call' }).click();
      const received = await waitForMedia(page);
      const result = await page.evaluate(() => window.finishRelayCall());
      assert.equal(result.kinds[0], 'offer');
      assert.ok(result.kinds.includes('answer') && result.kinds.filter((kind) => kind === 'ice').length >= 2);
      assert.deepEqual(result.selected, [['relay', 'relay'], ['relay', 'relay']]);
      assert.deepEqual({ freed: result.freed, tracksEnded: result.tracksEnded, socketsClosed: result.socketsClosed },
        { freed: 2, tracksEnded: true, socketsClosed: true });
      t.diagnostic(JSON.stringify({ ...result, received, browser: browser.version() }));
    } finally { await browser?.close(); await server.close(); }
  });
});

test('should place, receive and end a private call in two browser workspaces', { timeout: 50000 }, async (t) => {
  await withLoopbackTurn(async (grant) => {
    const server = await createServer({
      configFile: fileURLToPath(new URL('../vite.config.ts', import.meta.url)),
      server: { host: '127.0.0.1', port: 0 },
      optimizeDeps: { include: ['@hpke/core'] },
      plugins: [{
        name: 'call-workspace-fixture',
        resolveId(id) { if (id === '/__call-fixture__.js') return '\0call-workspace-fixture'; },
        load(id) {
          if (id !== '\0call-workspace-fixture') return;
          return `
            import { createElement, StrictMode } from 'react';
            import { createRoot } from 'react-dom/client';
            import { PrivateChatWorkspace } from '/src/chat/PrivateChatWorkspace.tsx';
            import { BrowserCallAccessOwner } from '/src/sdk/browserCallAccess.ts';
            import { bindBrowserCallDeviceKey } from '/src/sdk/browserCallDeviceKey.ts';
            import { verifyCallDeviceKeyProof } from '/src/sdk/browserCallDeviceKeyProof.ts';
            import { createStandaloneBrowserCallCipher } from '/src/sdk/browserStandaloneCallCipher.ts';
            import { getOrCreateBrowserDeviceKeys } from '/src/auth/storedDeviceKeys.ts';
            import '/src/styles.css';
            import '@astryxdesign/core/reset.css';
            import '@astryxdesign/core/astryx.css';
            import '@astryxdesign/theme-neutral/theme.css';
            import '/src/chat/workspace.css';
            ${createObservedCallMedia.toString()}
            window.installCallWorkspace = ${installCallWorkspace.toString()};
          `;
        },
      }],
    });
    let browser;
    try {
      await server.listen();
      browser = await launchTestBrowser();
      const first = await browser.newPage();
      const second = await browser.newPage({ viewport: { width: 390, height: 750 } });
      const browserEvents = [first, second].map((page) => {
        const logs = [];
        page.on('console', (message) => { if (message.text().startsWith('im_call_')) logs.push(message.text()); });
        page.on('pageerror', (error) => logs.push(error.message));
        return logs;
      });
      const alice = { appId: '7', accountId: '9007199254740993', deviceId: '9007199254740995', deviceName: 'Alice 的浏览器',
        relayOnly: true, deviceKeyRef: 'mp_dk_00000000000000000000000001' };
      const bob = { appId: '7', accountId: '9007199254740994', deviceId: '9007199254740996', deviceName: 'Bob 的浏览器',
        relayOnly: true, deviceKeyRef: 'mp_dk_00000000000000000000000002' };
      const published = new Map();
      const expiredRevision = '9007199254741000';
      const attempts = [];
      const registry = {
        readRevision(deviceRef) {
          return published.get(deviceRef)?.revision ?? (deviceRef === `dev_${alice.deviceId}` ? expiredRevision : '0');
        },
        registerKey(proof) {
          const { deviceRef } = proof.owner;
          attempts.push({ deviceRef, revision: proof.revision });
          assert.equal(BigInt(proof.revision), BigInt(registry.readRevision(deviceRef)) + 1n);
          published.set(deviceRef, proof);
          if (deviceRef === `dev_${alice.deviceId}`) throw new Error('The signed key was stored but its receipt was lost');
          return { revision: proof.revision, replayed: false };
        },
        readKey(account, device, revision) {
          const proof = published.get(`dev_${device}`);
          return proof?.owner.userId === account && (revision === undefined || proof.revision === revision) ? proof : null;
        },
      };
      const outbound = [];
      let holdOffer = false;
      let delayedCallId;
      let signalOfferQueued;
      let releaseOffer;
      let loseOfferReceipt = false;
      let lostReceiptCallId;
      const ringing = second.getByRole('dialog', { name: '来电' });
      const address = `http://127.0.0.1:${server.httpServer.address().port}/__call-fixture__`;
      const html = await server.transformIndexHtml('/__call-fixture__', '<!doctype html><html lang="zh"><head><meta charset="UTF-8"><meta name="viewport" content="width=device-width,initial-scale=1"></head><body><div id="root"></div><script type="module" src="/__call-fixture__.js"></script></body></html>');
      await Promise.all([
        mountCallWorkspace(first, second, address, html, { grant, self: alice, peer: bob, name: 'Bob' }, {
          ...registry,
          async beforeDeliver(event) {
            if (holdOffer && event.signalType === 'offer') {
              holdOffer = false;
              delayedCallId = event.callId;
              await new Promise((resolve) => {
                releaseOffer = resolve;
                signalOfferQueued();
              });
            }
            outbound.push({ callId: event.callId, kind: event.signalType ?? event.kind });
          },
          async afterDeliver(event) {
            if (!loseOfferReceipt || event.signalType !== 'offer') return;
            loseOfferReceipt = false;
            await ringing.waitFor({ timeout: 5_000 });
            lostReceiptCallId = event.callId;
            throw new Error('The fixture delivered the offer and lost the response');
          },
        }),
        mountCallWorkspace(second, first, address, html, { grant, self: bob, peer: alice, name: 'Alice' }, registry),
      ]);
      const publications = [alice, bob].map((device) => {
        const deviceRef = `dev_${device.deviceId}`;
        return { deviceRef, revision: published.get(deviceRef)?.revision };
      });
      assert.deepEqual(publications.map(({ revision }) => revision), ['9007199254741001', '1']);
      assert.equal(attempts.length, 2);

      await second.evaluate(({ alice, bob }) => window.callWorkspace.deliver({
        kind: 'signal', signalType: 'offer', callId: 'unauthenticated-offer', appId: alice.appId,
        senderAccountId: alice.accountId, senderDeviceId: alice.deviceId,
        targetAccountId: bob.accountId, targetDeviceId: bob.deviceId,
        encryptedSignal: new Uint8Array(28), createdAt: String(Date.now()),
      }), { alice, bob });
      await second.waitForFunction(() => window.callWorkspace.diagnostics().disposed === 1);
      assert.equal(await ringing.count(), 0);
      assert.equal(await second.evaluate(() => window.callWorkspace.captures.length), 0);

      await first.getByRole('button', { name: 'Bob', exact: false }).click();
      await first.getByRole('button', { name: '发起通话' }).press('Enter');
      const picker = first.getByRole('dialog', { name: '发起通话' });
      assert.equal(await picker.getByRole('radio', { name: bob.deviceName }).isChecked(), true);
      await picker.getByRole('button', { name: '视频通话' }).click();
      try {
        await ringing.getByText('Alice', { exact: true }).waitFor({ timeout: 10_000 });
        assert.equal(await second.evaluate(() => window.callWorkspace.diagnostics().decryptedOffers), 1);
        await second.waitForFunction(() => window.callWorkspace.events.includes('ice'));
        assert.equal(await second.evaluate(() => window.callWorkspace.captures.length), 0);
        await ringing.getByRole('button', { name: '视频接听' }).click();
        await Promise.all([first, second].map((page) => page.getByText('通话中', { exact: true }).waitFor({ timeout: 15_000 })));
      } catch (error) {
        const state = await Promise.all([first, second].map((page) => page.evaluate(() => window.callWorkspace.diagnostics())));
        throw new Error(JSON.stringify({ state, browserEvents }), { cause: error });
      }
      await Promise.all([[first, 'answer'], [second, 'ice']].map(async ([page, signalType]) => {
        const replay = await page.evaluate((kind) => window.callWorkspace.queueMailboxReplay(kind), signalType);
        await page.waitForFunction((itemId) => window.callWorkspace.acknowledged.includes(itemId), replay.itemId);
        assert.equal(await page.evaluate((key) => window.callWorkspace.decryptions.get(key), replay.key), 1);
      }));
      const received = await Promise.all([first, second].map(async (page) => {
        const deadline = Date.now() + 15_000;
        while (Date.now() < deadline) {
          const sample = await page.evaluate(() => window.callWorkspace.statistics());
          if (sample.audio > 0 && sample.video > 0 && sample.selected.join('/') === 'relay/relay'
            && sample.attached.join('/') === 'audio/video') return sample;
          await delay(100);
        }
        assert.fail('The private call must attach and receive audio and video over the selected relay pair');
      }));
      const heldCandidate = await first.evaluate(() => window.callWorkspace.freshIce());
      await second.evaluate((event) => window.callWorkspace.holdIce(event), heldCandidate);
      await second.waitForFunction(() => window.callWorkspace.isIceHeld());
      try {
        await first.getByRole('button', { name: '挂断' }).press('Enter');
        await second.getByRole('dialog', { name: '通话' }).waitFor({ state: 'detached', timeout: 5_000 });
        await second.getByText('对方已结束通话。', { exact: true }).waitFor();
        const receiver = await second.evaluate(() => window.callWorkspace.heldIceMedia());
        assert.deepEqual(receiver, { iceHeld: true, tracks: [['audio', 'ended'], ['video', 'ended']], peerClosed: true });
      } finally { await second.evaluate(() => window.callWorkspace.releaseIce()); }
      assert.equal(await first.getByRole('button', { name: '发起通话' }).evaluate((button) => document.activeElement === button), true);

      const delayedCallEvents = () => outbound.filter(({ callId }) => callId === delayedCallId).map(({ kind }) => kind);
      holdOffer = true;
      const offerQueued = new Promise((resolve) => { signalOfferQueued = resolve; });
      await first.getByRole('button', { name: '发起通话' }).press('Enter');
      await picker.getByRole('button', { name: '视频通话' }).click();
      try {
        await Promise.race([offerQueued, delay(10_000, undefined, { ref: false }).then(() => {
          throw new Error('The second call did not submit a delayed offer');
        })]);
        await first.getByRole('button', { name: '挂断' }).press('Enter');
        await first.getByRole('dialog', { name: '通话' }).waitFor({ state: 'detached' });
        assert.equal(await first.evaluate(() => window.callWorkspace.captures.at(-1)
          .stream.getTracks().every((track) => track.readyState === 'ended')), true);
        assert.deepEqual(delayedCallEvents(), []);
      } finally { releaseOffer?.(); }
      await first.waitForFunction(() => window.callWorkspace.diagnostics().disposed === 2);
      await second.waitForFunction(() => window.callWorkspace.events.filter((event) => event === 'terminal').length === 2);
      await ringing.waitFor({ state: 'detached' });
      assert.deepEqual(delayedCallEvents(), ['offer', 'terminal']);
      assert.equal(await second.evaluate(() => window.callWorkspace.captures.length), 1);

      loseOfferReceipt = true;
      await first.getByRole('button', { name: '发起通话' }).press('Enter');
      await picker.getByRole('button', { name: '视频通话' }).click();
      await first.getByText('暂时无法连接通话，请重试。', { exact: true }).waitFor();
      await second.waitForFunction(() => window.callWorkspace.events.filter((event) => event === 'terminal').length === 3, undefined, { timeout: 5_000 });
      await ringing.waitFor({ state: 'detached' });
      await first.waitForFunction(() => window.callWorkspace.diagnostics().disposed === 3);
      assert.ok(lostReceiptCallId, 'the recipient must have presented the call before the receipt was lost');
      const lostReceiptCallEvents = outbound.filter(({ callId }) => callId === lostReceiptCallId).map(({ kind }) => kind);
      assert.deepEqual(lostReceiptCallEvents, ['offer', 'terminal']);
      assert.equal(await second.evaluate(() => window.callWorkspace.captures.length), 1);

      const beforeDenied = await second.evaluate(() => {
        window.callWorkspace.denyNextVideo();
        return window.callWorkspace.diagnostics();
      });
      await first.getByRole('button', { name: '发起通话' }).press('Enter');
      await picker.getByRole('button', { name: '视频通话' }).click();
      await ringing.getByRole('button', { name: '视频接听' }).press('Enter');
      await ringing.getByRole('alert').getByText('无法使用麦克风或摄像头。可以重新接听或拒接。', { exact: true }).waitFor({ timeout: 5000 });
      const afterDenied = await second.evaluate(() => window.callWorkspace.diagnostics());
      assert.equal(afterDenied.captures, 1);
      assert.equal(afterDenied.disposed, beforeDenied.disposed, 'A denied capture should retain the active incoming handle');
      await ringing.getByRole('button', { name: '接听', exact: true }).press('Enter');
      await Promise.all([first, second].map((page) => page.getByText('通话中', { exact: true }).waitFor({ timeout: 10_000 })));
      const afterRetry = await second.evaluate(() => ({
        peerConnections: window.callWorkspace.diagnostics().connections.length,
        decryptedOffers: window.callWorkspace.diagnostics().decryptedOffers,
        tracks: window.callWorkspace.captures.at(-1).stream.getTracks().map((track) => track.kind),
      }));
      assert.deepEqual(afterRetry, {
        peerConnections: afterDenied.connections.length, decryptedOffers: afterDenied.decryptedOffers, tracks: ['audio'],
      });
      await first.waitForFunction(async () => {
        const received = await window.callWorkspace.statistics();
        return received.audio > 0 && received.selected.join('/') === 'relay/relay';
      }, null, { timeout: 9000 });
      await first.getByRole('button', { name: '挂断', exact: true }).press('Enter');
      await second.getByRole('dialog', { name: '通话' }).waitFor({ state: 'detached' });

      const cleanup = await Promise.all([first, second].map((page) => page.evaluate(() => window.callWorkspace.cleanup())));
      assert.equal(cleanup[0].opened, 4);
      assert.ok(cleanup[1].opened >= 4, 'The recipient uses a handle for an invalid offer, two accepted calls and a withdrawn invitation');
      for (const { opened, ...resources } of cleanup) {
        assert.deepEqual(resources, { freed: opened, tracksEnded: true, socketsClosed: true });
      }
      t.diagnostic(JSON.stringify({ browser: browser.version(), received, cleanup, incomingIceBeforeAccept: true,
        usedAuthenticatedHpkeWithSeparateDeviceKeys: true,
        automaticPublications: publications, lostKeyReceiptRecovered: true,
        unauthenticatedOfferHidden: true, authenticatedBeforeRingingWithoutMedia: true,
        repeatedAnswerAndIceAcknowledgedWithoutSecondDecryption: true,
        remoteTracksStoppedWhileIceDecryptionHeld: true,
        mediaStoppedBeforeDelayedOffer: true, delayedOfferThenTerminal: delayedCallEvents(), lostReceiptCallEvents,
        deniedCameraRetriedOnSameController: true, didNotDecryptOfferAgain: true, retriedMedia: afterRetry.tracks,
        retryAudioReceivedOverTurn: true }));
    } finally { await browser?.close(); await server.close(); }
  });
});

/** Mounts the app with an isolated authenticated SDK fixture and native RTC on a real page. */
async function mountCallWorkspace(page, other, address, html, options, { beforeDeliver, afterDeliver, registerKey, readKey, readRevision }) {
  await page.exposeFunction('publishFixtureCallKey', registerKey);
  await page.exposeFunction('readFixtureCallKey', readKey);
  await page.exposeFunction('readFixtureCallKeyRevision', () => readRevision(`dev_${options.self.deviceId}`));
  await page.exposeFunction('sendFixtureCallEvent', async (event) => {
    await beforeDeliver?.(event);
    const delivered = await other.evaluate((value) => window.callWorkspace.deliver(value), event);
    await afterDeliver?.(event);
    return delivered;
  });
  await page.route(address, (route) => route.fulfill({ contentType: 'text/html', body: html }));
  await page.goto(address);
  await page.waitForFunction(() => typeof window.installCallWorkspace === 'function');
  await page.evaluate((fixture) => window.installCallWorkspace(fixture), options);
  await page.waitForFunction(() => window.callWorkspace.listening());
}

/** Runs in the fixture module with app imports resolved by Vite. */
async function installCallWorkspace({ grant, self, peer, name }) {
  const scope = { appId: self.appId, userId: self.accountId, deviceRef: `dev_${self.deviceId}` };
  const media = createObservedCallMedia();
  const { captures, peers } = media;
  const lifetime = new AbortController();
  const { signer } = await getOrCreateBrowserDeviceKeys();
  const load = bindBrowserCallDeviceKey(scope, self.deviceKeyRef, lifetime.signal, signer.sign);
  const authenticated = createStandaloneBrowserCallCipher(scope, lifetime.signal, load, {
    async publish(proof) {
      return window.publishFixtureCallKey({ ...proof, publicKey: [...proof.publicKey], signature: [...proof.signature],
        signingPublicKey: [...signer.publicKey] });
    },
    ownRevision: () => window.readFixtureCallKeyRevision(),
    async authorizationExpiresAt() { return new Date(Date.now() + 1_200_000).toISOString(); },
    async get(accountId, deviceId, revision) {
      const record = await window.readFixtureCallKey(accountId, deviceId, revision);
      if (!record) return null;
      const device = deviceId === self.deviceId ? self : peer;
      const owner = { appId: device.appId, userId: device.accountId, deviceRef: `dev_${device.deviceId}`,
        deviceKeyRef: device.deviceKeyRef };
      return verifyCallDeviceKeyProof({ ...record, publicKey: new Uint8Array(record.publicKey), signature: new Uint8Array(record.signature) },
        owner, new Uint8Array(record.signingPublicKey), BigInt(Math.floor(Date.now() / 1000)));
    },
  });
  const decryptions = new Map();
  let heldIce;
  let outgoingIce;
  /** Gives the fixture a stable counter key for each exact ciphertext. */
  const ciphertextKey = (kind, bytes) => `${kind}:${bytes.join(',')}`;
  const cipher = {
    prepare: authenticated.prepare,
    async seal(payload, route) {
      if (payload.kind === 'ice') outgoingIce = { payload, route };
      return authenticated.seal(payload, route);
    },
    async open(bytes, route, kind) {
      const decoded = await authenticated.open(bytes, route, kind);
      const key = ciphertextKey(kind, bytes);
      decryptions.set(key, (decryptions.get(key) ?? 0) + 1);
      if (heldIce?.key === key) await new Promise((resolve) => { heldIce.release = resolve; });
      return decoded;
    },
  };
  const ready = [];
  const events = [];
  const recentSignals = new Map();
  const mailbox = new Map();
  const acknowledged = [];
  let captureAttempts = 0;
  let denyVideo = false;
  let opened = 0;
  let disposed = 0;
  let registered = false;
  let pending;
  /** Makes one synthetic camera and microphone stream following the page's user gesture. */
  async function capture({ audio, video }) {
    captureAttempts++;
    if (video && denyVideo) {
      denyVideo = false;
      throw new DOMException('Camera access denied by fixture', 'NotAllowedError');
    }
    return media.capture({ audio, video });
  }
  Object.defineProperty(navigator, 'mediaDevices', { value: { getUserMedia: capture }, configurable: true });
  const calls = new BrowserCallAccessOwner({
    scope,
    async subscribe() {
      return {
        recv: () => ready.length ? Promise.resolve(ready.shift()) : new Promise((resolve, reject) => { pending = { resolve, reject }; }),
        close() { pending?.reject(new Error('Subscription closed')); pending = undefined; },
        free() {},
      };
    },
    async register() {
      if (!await window.readFixtureCallKey(self.accountId, self.deviceId)) throw new Error('The device advertised before key publication');
      registered = true;
      return { expiresAt: String(Date.now() + 60_000), async unregister() {}, free() {} };
    },
    async pull() {
      const batch = new Map(mailbox);
      return {
        items: [...batch.keys()].map((itemId) => ({ itemId })),
        async readCallEvent(itemId) { return batch.get(itemId) ?? null; },
        async acknowledge(ids) {
          ids.forEach((id) => { mailbox.delete(id); acknowledged.push(id); });
          return { deletedItemIds: ids, missingItemIds: [] };
        },
        free() {},
      };
    },
    async list(account) { if (account !== peer.accountId) throw new Error('Incorrect directory account'); return [peer]; },
    async open(callId, account, device) {
      if (account !== peer.accountId || device !== peer.deviceId) throw new Error('Incorrect call device');
      opened++;
      const send = (signalType, bytes) => window.sendFixtureCallEvent({
        kind: 'signal', callId, appId: self.appId, senderAccountId: self.accountId, senderDeviceId: self.deviceId,
        targetAccountId: peer.accountId, targetDeviceId: peer.deviceId,
        signalType, encryptedSignal: [...bytes], createdAt: String(Date.now()),
      });
      return {
        async invite(bytes) { await send('offer', bytes); return 'relay'; },
        answer: (bytes) => send('answer', bytes),
        async sendIce(bytes) { await send('ice', bytes); return 'relay'; },
        hangup: () => window.sendFixtureCallEvent({ kind: 'terminal', callId, state: 'ended' }),
        free() { disposed++; },
      };
    },
    async getGrant() { return grant; },
  }, cipher);
  const port = {
    async getDialogs() { return { dialogs: [{ peerId: peer.accountId, topSequence: '0', readInbox: '0', readOutbox: '0', unread: 0 }], nextOffset: null }; },
    async verifyPeer(userId) { return { userId, displayName: userId === peer.accountId ? name : '当前账号' }; },
    async getHistory() { return { messages: [], topSequence: '0' }; },
    subscribeChanges: () => () => {},
  };
  window.callWorkspace = {
    events, captures, acknowledged, decryptions,
    denyNextVideo() { denyVideo = true; },
    listening: () => !!pending && registered,
    diagnostics() {
      return { events, captureAttempts, captures: captures.length, disposed, notice: document.querySelector('.call-notice')?.textContent,
        decryptedOffers: [...decryptions.entries()].reduce((total, [key, times]) => key.startsWith('offer:') ? total + times : total, 0),
        connections: peers.map((connection) => [connection.connectionState, connection.signalingState, connection.iceConnectionState]),
        dialog: document.querySelector('dialog')?.textContent };
    },
    deliver(event) {
      events.push(event.signalType ?? event.kind);
      if (event.encryptedSignal) event.encryptedSignal = new Uint8Array(event.encryptedSignal);
      if (event.signalType === 'answer' || event.signalType === 'ice') recentSignals.set(event.signalType, event);
      const waiting = pending;
      pending = undefined;
      if (waiting) waiting.resolve(event);
      else ready.push(event);
    },
    /** Adds a copy of an online signal to the next offline mailbox batch. */
    queueMailboxReplay(kind) {
      const original = recentSignals.get(kind);
      if (!original) throw new Error(`The online delivery of ${kind} is missing`);
      const itemId = `replay-${kind}`;
      const encryptedSignal = original.encryptedSignal.slice();
      mailbox.set(itemId, { ...original, encryptedSignal });
      return { itemId, key: ciphertextKey(kind, encryptedSignal) };
    },
    /** Encrypts a previously delivered candidate again on its original sender device. */
    async freshIce() {
      const { payload, route } = outgoingIce;
      const encryptedSignal = [...await authenticated.seal(payload, route)];
      return { kind: 'signal', signalType: 'ice', callId: route.callId, appId: self.appId,
        senderAccountId: self.accountId, senderDeviceId: self.deviceId, targetAccountId: peer.accountId,
        targetDeviceId: peer.deviceId, createdAt: String(Date.now()), encryptedSignal };
    },
    /** Holds decryption of one authenticated candidate while processing a remote terminal notice. */
    holdIce(event) {
      heldIce = { key: ciphertextKey('ice', event.encryptedSignal) };
      this.deliver(event);
    },
    isIceHeld() { return typeof heldIce?.release === 'function'; },
    heldIceMedia() {
      const tracks = captures.at(-1).stream.getTracks().map((track) => [track.kind, track.readyState]);
      return { iceHeld: this.isIceHeld(), tracks: tracks.sort(), peerClosed: peers.at(-1).signalingState === 'closed' };
    },
    releaseIce() {
      heldIce?.release?.();
      heldIce = undefined;
    },
    statistics: () => media.statistics(),
    async cleanup() {
      lifetime.abort();
      await media.releaseGenerators();
      return { opened, freed: disposed, tracksEnded: captures.every(({ stream }) => stream.getTracks().every((track) => track.readyState === 'ended')),
        socketsClosed: peers.every((connection) => connection.connectionState === 'closed') };
    },
  };
  createRoot(document.querySelector('#root')).render(createElement(StrictMode, null,
    createElement(PrivateChatWorkspace, { scope, port, calls, onLogout: async () => {} })));
}

/** Polls actual RTP counters, awaiting each browser stats request before testing the result. */
async function waitForMedia(page) {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    const received = await page.evaluate(async () => {
      const { peers, remoteKinds, errors } = window.relayFixture;
      if (errors.length) throw new Error('Candidate delivery failed');
      if (!peers.every((peer) => peer.connectionState === 'connected') || remoteKinds.length !== 2) return null;
      const inbound = [...(await peers[1].getStats()).values()].filter((report) => report.type === 'inbound-rtp');
      const bytes = { audio: 0, video: 0 };
      for (const report of inbound) {
        if (report.kind in bytes) bytes[report.kind] += report.bytesReceived ?? 0;
      }
      return bytes.audio > 0 && bytes.video > 0 ? bytes : null;
    });
    if (received) return received;
    await delay(100);
  }
  assert.fail('Both peers must connect and receive positive synthetic audio and video RTP bytes');
}
