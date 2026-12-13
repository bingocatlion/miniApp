import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { createServer } from 'vite';
import { launchTestBrowser } from './browser-test-engine.mjs';

/** Runs key lifecycle assertions in a fresh browser storage partition. */
async function withDeviceBrowser(run) {
  const server = await createServer({
    configFile: new URL('../vite.config.ts', import.meta.url).pathname,
    server: { host: '127.0.0.1', port: 0 },
    optimizeDeps: { include: ['@hpke/core'] },
  });
  await server.listen();
  let browser;
  try {
    browser = await launchTestBrowser();
    const context = await browser.newContext();
    await run(context, `http://127.0.0.1:${server.httpServer.address().port}`);
  } finally {
    await browser?.close();
    await server.close();
  }
}

test('should_restore_nonextractable_device_keys_and_noise_identity_after_reload', { timeout: 30000 }, async () => {
  await withDeviceBrowser(async (context, origin) => {
    const page = await context.newPage();
    await page.goto(origin);
    const first = await page.evaluate(async () => {
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const keys = await getOrCreateBrowserDeviceKeys();
      return { deviceId: keys.deviceId, publicKey: [...keys.signer.publicKey], noise: [...keys.noisePrivateKey] };
    });
    await page.reload();
    const restored = await page.evaluate(async () => {
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const keys = await getOrCreateBrowserDeviceKeys();
      const input = new Uint8Array([1, 2, 3, 4]);
      const proof = await keys.signer.sign(input);
      const publicKey = await crypto.subtle.importKey('raw', keys.signer.publicKey, 'Ed25519', false, ['verify']);
      const valid = await crypto.subtle.verify('Ed25519', publicKey, proof, input);
      const db = await new Promise((resolve, reject) => {
        const request = indexedDB.open('mp-im-browser-device-v1');
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      });
      const record = await new Promise((resolve, reject) => {
        const request = db.transaction('keys').objectStore('keys').get('device');
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      });
      db.close();
      let exportRejected = false;
      try { await crypto.subtle.exportKey('pkcs8', record.signingKeys.privateKey); }
      catch { exportRejected = true; }
      return {
        deviceId: keys.deviceId, publicKey: [...keys.signer.publicKey], noise: [...keys.noisePrivateKey],
        valid, exportRejected,
      };
    });
    assert.equal(restored.deviceId, first.deviceId);
    assert.deepEqual(restored.publicKey, first.publicKey);
    assert.deepEqual(restored.noise, first.noise);
    assert.equal(restored.valid, true);
    assert.equal(restored.exportRejected, true);
  });
});

test('should accept the shared call key proof vector only for its authenticated live device', { timeout: 30000 }, async () => {
  const fixture = JSON.parse(await readFile(new URL('../../../../docs/contracts/fixtures/wire2-call-device-key-proof.json', import.meta.url), 'utf8'));
  await withDeviceBrowser(async (context, origin) => {
    const page = await context.newPage();
    await page.goto(origin);
    const observed = await page.evaluate(async (fixture) => {
      const { callDeviceKeySigningInput, verifyCallDeviceKeyProof } = await import('/src/sdk/browserCallDeviceKeyProof.ts');
      const fromHex = (value) => Uint8Array.from(value.match(/../g), (byte) => parseInt(byte, 16));
      const proof = { owner: fixture.scope, revision: fixture.revision, expiresAt: fixture.expiresAt,
        publicKey: fromHex(fixture.publicKeyHex), signature: fromHex(fixture.signatureHex) };
      const signer = fromHex(fixture.signingPublicKeyHex);
      const beforeExpiry = BigInt(fixture.expiresAt) - 1n;
      const input = [...callDeviceKeySigningInput(proof)].map((byte) => byte.toString(16).padStart(2, '0')).join('');
      const accepted = await verifyCallDeviceKeyProof(proof, fixture.scope, signer, beforeExpiry);
      const rejected = (operation) => operation.then(() => false, () => true);
      const tampered = proof.publicKey.slice();
      tampered[0] ^= 1;
      return { input, revision: accepted.revision, acceptsIsolatedCopy: accepted.publicKey !== proof.publicKey,
        wrongDevice: await rejected(verifyCallDeviceKeyProof(proof, { ...fixture.scope, deviceRef: 'dev_99' }, signer, beforeExpiry)),
        wrongKey: await rejected(verifyCallDeviceKeyProof(proof, fixture.scope, new Uint8Array(32), beforeExpiry)),
        expired: await rejected(verifyCallDeviceKeyProof(proof, fixture.scope, signer, beforeExpiry + 1n)),
        tampered: await rejected(verifyCallDeviceKeyProof({ ...proof, publicKey: tampered }, fixture.scope, signer, beforeExpiry)),
        changedRevision: await rejected(verifyCallDeviceKeyProof({ ...proof, revision: '13' }, fixture.scope, signer, beforeExpiry)),
        changedExpiry: await rejected(verifyCallDeviceKeyProof({ ...proof, expiresAt: '1893456001' }, fixture.scope, signer, beforeExpiry)) };
    }, fixture);
    assert.deepEqual(observed, { input: fixture.signingInputHex, revision: fixture.revision, acceptsIsolatedCopy: true,
      wrongDevice: true, wrongKey: true, expired: true, tampered: true, changedRevision: true, changedExpiry: true });
  });
});

test('should open the RFC 9180 Auth vector with a nonextractable recipient key and reject different associated data', { timeout: 30000 }, async () => {
  await withDeviceBrowser(async (context, origin) => {
    const page = await context.newPage();
    await page.goto(origin);
    const observed = await page.evaluate(async () => {
      const { openCallHpke } = await import('/src/sdk/browserCallHpke.ts');
      // RFC 9180 A.1.3 and A.1.3.1, sequence 0.
      const fromHex = (value) => Uint8Array.from(value.match(/../g), (byte) => parseInt(byte, 16));
      const privateKey = await crypto.subtle.importKey('pkcs8', fromHex('302e020100300506032b656e04220420'
        + 'fdea67cf831f1ca98d8e27b1f6abeb5b7745e9d35348b80fa407ff6958f9137e'), 'X25519', false, ['deriveBits']);
      const publicKey = await crypto.subtle.importKey('raw',
        fromHex('1632d5c2f71c2b38d0a8fcc359355200caa8b1ffdf28618080466c909cb69b2e'), 'X25519', true, []);
      const sender = fromHex('8b0c70873dc5aecb7f9ee4e62406a397b350e57012be45cf53b7105ae731790b');
      const ciphertext = fromHex('23fb952571a14a25e3d678140cd0e5eb47a0961bb18afcf85896e5453c312e76'
        + '5fd92cc9d46dbf8943e72a07e42f363ed5f721212cd90bcfd072bfd9f44e06b80fd17824947496e21b680c141b');
      const info = fromHex('4f6465206f6e2061204772656369616e2055726e');
      const recipient = { publicKey, privateKey };
      const result = await openCallHpke(recipient, sender, ciphertext, info, fromHex('436f756e742d30'));
      const rejected = await openCallHpke(recipient, sender, ciphertext, info, fromHex('436f756e742d31'))
        .then(() => false, () => true);
      return { result: new TextDecoder().decode(result), rejected, extractable: privateKey.extractable };
    });
    assert.deepEqual(observed, { result: 'Beauty is truth, truth beauty', rejected: true, extractable: false });
  });
});

test('should encrypt call signals for the exact device revisions route and signal kind', { timeout: 30000 }, async () => {
  await withDeviceBrowser(async (context, origin) => {
    const page = await context.newPage();
    await page.goto(origin);
    const observed = await page.evaluate(async () => {
      const { bindBrowserCallDeviceKey } = await import('/src/sdk/browserCallDeviceKey.ts');
      const { createPublishedDeviceCallCipher } = await import('/src/sdk/browserCallSignalCipher.ts');
      const base = 'mp_dk_0000000000000000000000000';
      const sender = { appId: '4', userId: '9007199254740993', deviceRef: 'dev_9007199254740995' };
      const recipient = { ...sender, userId: '9007199254740994', deviceRef: 'dev_9007199254740996' };
      const other = { ...recipient, deviceRef: 'dev_9007199254740997' };
      const revisions = ['9007199254740998', '9007199254740999', '1'];
      const scopes = [sender, recipient, other];
      const lifetimes = scopes.map(() => new AbortController());
      const sign = async () => { throw new Error('unexpected proof generation'); };
      const loaders = scopes.map((scope, index) => bindBrowserCallDeviceKey(scope, base + (index + 1), lifetimes[index].signal, sign));
      const records = [];
      for (let index = 0; index < scopes.length; index++) {
        const local = await loaders[index]();
        records.push({ owner: { ...scopes[index], deviceKeyRef: base + (index + 1) }, revision: revisions[index],
          publicKey: local.publicKey, expiresAt: '1893456000' });
      }
      const directory = {
        async get(user, device, revision) {
          return records.find((record) => record.owner.userId === user && record.owner.deviceRef === 'dev_' + device
            && (revision === undefined || record.revision === revision)) ?? null;
        },
        async publish() { throw new Error('unexpected publication'); },
      };
      const [alice, bob, third] = scopes.map((scope, index) =>
        createPublishedDeviceCallCipher(scope, lifetimes[index].signal, loaders[index], directory));
      const routeDevice = ({ appId, userId, deviceRef }) => ({ appId, accountId: userId, deviceId: deviceRef.slice(4) });
      const route = { callId: 'device-proof-fixture', sender: routeDevice(sender), recipient: routeDevice(recipient) };
      const offer = { kind: 'offer', sdp: 'private-offer-fixture' };
      const encrypted = await alice.seal(offer, route);
      const repeated = await alice.seal(offer, route);
      const accepted = await bob.open(encrypted, route, 'offer');
      const rejects = (result) => result.then(() => false, () => true);
      const tampered = encrypted.slice();
      tampered[tampered.length - 1] ^= 1;
      const wrongRevision = encrypted.slice();
      wrongRevision[8] ^= 1;
      const wrongCall = await rejects(bob.open(encrypted, { ...route, callId: 'different-call' }, 'offer'));
      const wrongKind = await rejects(bob.open(encrypted, route, 'answer'));
      const wrongRecipient = await rejects(third.open(encrypted, { ...route, recipient: routeDevice(other) }, 'offer'));
      const rejectsTamper = await rejects(bob.open(tampered, route, 'offer'));
      const rejectsRevision = await rejects(bob.open(wrongRevision, route, 'offer'));
      const originalExpiry = records[1].expiresAt;
      records[1].expiresAt = String(Math.floor(Date.now() / 1_000) + 60);
      const rejectsSoonExpiringRecipient = await rejects(alice.seal(offer, route));
      const acceptsRetainedOffer = await bob.open(encrypted, route, 'offer');
      records[1].expiresAt = originalExpiry;
      lifetimes[1].abort();
      return { accepted, wrongCall, wrongKind, wrongRecipient, rejectsTamper, rejectsRevision,
        rejectsSoonExpiringRecipient, acceptsRetainedOffer,
        freshEncapsulation: encrypted.some((byte, index) => byte !== repeated[index]),
        noPlaintext: !new TextDecoder().decode(encrypted).includes(offer.sdp),
        afterLogout: await rejects(bob.open(encrypted, route, 'offer')) };
    });
    assert.deepEqual(observed, { accepted: { kind: 'offer', sdp: 'private-offer-fixture' },
      wrongCall: true, wrongKind: true, wrongRecipient: true, rejectsTamper: true, rejectsRevision: true,
      rejectsSoonExpiringRecipient: true, acceptsRetainedOffer: { kind: 'offer', sdp: 'private-offer-fixture' },
      freshEncapsulation: true, noPlaintext: true, afterLogout: true });
  });
});

test('should rotate once across tabs and recover an offline offer with the retained recipient key', { timeout: 30000 }, async () => {
  await withDeviceBrowser(async (context, origin) => {
    const started = Math.floor(Date.now() / 1_000);
    let seconds = started;
    const from = { appId: '7', accountId: '9007199254740993', deviceId: '9007199254740995' };
    const to = { ...from, accountId: '9007199254740994', deviceId: '9007199254740996' };
    const route = { callId: 'queued-before-key-rotation', sender: from, recipient: to };
    const offer = { kind: 'offer', sdp: 'preserve pre-rotation offer' };
    const directory = new Map();
    let failBeforeCommit = false;
    const attemptedKeys = [];
    const pages = await Promise.all([context.newPage(), context.newPage(), context.newPage()]);
    for (const page of pages) {
      await page.exposeFunction('readCallFixtureKey', (account, revision) => {
        const revisions = directory.get(account) ?? [];
        const selected = revision === undefined ? revisions.at(-1) : revisions.find((row) => row.revision === revision);
        return selected && +selected.expiresAt > seconds ? selected : null;
      });
      await page.exposeFunction('readCallFixtureRevision', (account) => directory.get(account)?.at(-1)?.revision ?? '0');
      await page.exposeFunction('publishCallFixtureKey', (record) => {
        const account = record.owner.userId;
        const revisions = directory.get(account) ?? [];
        assert.equal(BigInt(record.revision), BigInt(revisions.at(-1)?.revision ?? '0') + 1n);
        if (account === to.accountId && revisions.length) {
          attemptedKeys.push(record.publicKey);
          if (failBeforeCommit) { failBeforeCommit = false; throw new Error('directory temporarily unavailable before commit'); }
        }
        directory.set(account, [...revisions, record]);
        return { revision: record.revision, replayed: false };
      });
      await page.goto(origin);
    }

    const [alice, bob, otherBob] = pages;
    /** Rebinds the real stored key and cipher without carrying any preceding page's private handles. */
    async function start(page, self) {
      await page.evaluate(async ({ self, seconds }) => {
        window.callTestSeconds = seconds;
        Date.now = () => window.callTestSeconds * 1_000;
        const { bindBrowserCallDeviceKey } = await import('/src/sdk/browserCallDeviceKey.ts');
        const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
        const { verifyCallDeviceKeyProof } = await import('/src/sdk/browserCallDeviceKeyProof.ts');
        const { createStandaloneBrowserCallCipher } = await import('/src/sdk/browserStandaloneCallCipher.ts');
        const scope = { appId: self.appId, userId: self.accountId, deviceRef: `dev_${self.deviceId}` };
        const keyRef = 'mp_dk_00000000000000000000000001';
        const lifetime = new AbortController();
        const { signer } = await getOrCreateBrowserDeviceKeys();
        const load = bindBrowserCallDeviceKey(scope, keyRef, lifetime.signal, signer.sign);
        const cipher = createStandaloneBrowserCallCipher(scope, lifetime.signal, load, {
          ownRevision: () => window.readCallFixtureRevision(self.accountId),
          async authorizationExpiresAt() { return new Date(Date.now() + 3_600_000).toISOString(); },
          publish: (proof) => window.publishCallFixtureKey({ ...proof, publicKey: [...proof.publicKey], signature: [...proof.signature],
            signingPublicKey: [...signer.publicKey] }),
          async get(account, device, revision) {
            const record = await window.readCallFixtureKey(account, revision);
            if (!record) return null;
            return verifyCallDeviceKeyProof({ ...record, publicKey: new Uint8Array(record.publicKey), signature: new Uint8Array(record.signature) },
              { appId: self.appId, userId: account, deviceRef: `dev_${device}`, deviceKeyRef: keyRef },
              new Uint8Array(record.signingPublicKey), BigInt(window.callTestSeconds));
          },
        });
        window.callRotation = { cipher, load, lifetime };
      }, { self, seconds });
    }
    const prep = (page) => page.evaluate(() => window.callRotation.cipher.prepare());
    const advance = async (value) => {
      seconds = value;
      await Promise.all(pages.map((page) => page.evaluate((tick) => { window.callTestSeconds = tick; }, seconds)));
    };
    await Promise.all([start(alice, from), start(bob, to), start(otherBob, to)]);
    await Promise.all(pages.map(prep));
    const oldRecipient = directory.get(to.accountId)[0];
    await advance(started + 470);
    const queued = await alice.evaluate(async ({ offer, route }) => [...await window.callRotation.cipher.seal(offer, route)], { offer, route });

    await advance(started + 482);
    failBeforeCommit = true;
    const settled = await Promise.allSettled([prep(bob), prep(otherBob)]);
    assert.deepEqual(settled.map(({ status }) => status).sort(), ['fulfilled', 'rejected']);
    assert.equal(directory.get(to.accountId).length, 2);
    assert.equal(attemptedKeys.length, 2);
    assert.deepEqual(attemptedKeys[0], attemptedKeys[1]);
    const newRecipient = directory.get(to.accountId)[1];
    assert.notDeepEqual(newRecipient.publicKey, oldRecipient.publicKey);
    await bob.reload();
    await start(bob, to);
    assert.deepEqual(await bob.evaluate(({ queued, route }) => window.callRotation.cipher.open(new Uint8Array(queued), route, 'offer'),
      { queued, route }), offer);
    const renewed = await alice.evaluate(async ({ offer, route }) => [...await window.callRotation.cipher.seal(offer, route)], { offer, route });
    assert.equal(new DataView(Uint8Array.from(renewed).buffer).getBigUint64(9), 2n);
    assert.deepEqual(await bob.evaluate(({ renewed, route }) => window.callRotation.cipher.open(new Uint8Array(renewed), route, 'offer'),
      { renewed, route }), offer);
    await bob.evaluate(async (old) => { window.callRotation.retained = await window.callRotation.load(new Uint8Array(old)); },
      oldRecipient.publicKey);

    await advance(started + 600);
    const retained = await bob.evaluate(async (oldPublicKey) => {
      const old = await window.callRotation.load(new Uint8Array(oldPublicKey)).then(() => true, () => false);
      const held = await window.callRotation.retained.deriveBits(new Uint8Array(oldPublicKey)).then(() => true, () => false);
      const database = await new Promise((resolve, reject) => {
        const request = indexedDB.open('mp-im-browser-call-device-v1');
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      });
      try {
        const stored = await new Promise((resolve, reject) => {
          const request = database.transaction('keys').objectStore('keys').getAll();
          request.onsuccess = () => resolve(request.result);
          request.onerror = () => reject(request.error);
        });
        return { old, held, onDisk: stored.some((record) => record.previous?.some((entry) =>
          [...new Uint8Array(entry.key.publicKey)].every((byte, index) => byte === oldPublicKey[index]))) };
      } finally { database.close(); }
    }, oldRecipient.publicKey);
    assert.deepEqual(retained, { old: false, held: false, onDisk: false });
    await advance(started + 1_083);
    await prep(bob);
    const afterExpiry = directory.get(to.accountId)[2];
    assert.equal(afterExpiry.revision, '3');
    assert.notDeepEqual(afterExpiry.publicKey, newRecipient.publicKey);
  });
});

test('should_refuse_corrupted_device_identity_without_registering_a_replacement', { timeout: 30000 }, async () => {
  await withDeviceBrowser(async (context, origin) => {
    const page = await context.newPage();
    await page.goto(origin);
    const result = await page.evaluate(async () => {
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const first = await getOrCreateBrowserDeviceKeys();
      const db = await new Promise((resolve) => {
        const request = indexedDB.open('mp-im-browser-device-v1');
        request.onsuccess = () => resolve(request.result);
      });
      await new Promise((resolve, reject) => {
        const transaction = db.transaction('keys', 'readwrite');
        const store = transaction.objectStore('keys');
        const request = store.get('device');
        request.onsuccess = () => store.put({ ...request.result, noisePrivateKey: new Uint8Array(1) }, 'device');
        transaction.oncomplete = resolve;
        transaction.onabort = () => reject(transaction.error);
      });
      db.close();
      try {
        const keys = await getOrCreateBrowserDeviceKeys();
        return { error: null, deviceId: keys.deviceId, first: first.deviceId };
      } catch (error) {
        return { error: error.message };
      }
    });
    assert.equal(result.error, 'Stored browser device keys are invalid; device recovery is required');
  });
});

test('should restore the wrapped call device key after reload and restrict its use to the current session', { timeout: 30000 }, async () => {
  await withDeviceBrowser(async (context, origin) => {
    const page = await context.newPage();
    const scope = { appId: '901', userId: '9007199254740993', deviceRef: 'dev_9007199254740995' };
    await page.goto(origin);
    const first = await page.evaluate(async (scope) => {
      const { bindBrowserCallDeviceKey } = await import('/src/sdk/browserCallDeviceKey.ts');
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const { verifyCallDeviceKeyProof } = await import('/src/sdk/browserCallDeviceKeyProof.ts');
      const { signer } = await getOrCreateBrowserDeviceKeys();
      const deviceKeyRef = 'mp_dk_00000000000000000000000001';
      const load = bindBrowserCallDeviceKey(scope, deviceKeyRef, new AbortController().signal, signer.sign);
      const deviceKey = await load();
      const proof = await deviceKey.prove('1', '1893456000');
      const verified = await verifyCallDeviceKeyProof(proof, { ...scope, deviceKeyRef }, signer.publicKey, 1800000000n);
      return { publicKey: [...deviceKey.publicKey], provenPublicKey: [...verified.publicKey] };
    }, scope);
    await page.reload();
    const restored = await page.evaluate(async (scope) => {
      const { bindBrowserCallDeviceKey } = await import('/src/sdk/browserCallDeviceKey.ts');
      const lifetime = new AbortController();
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const { signer } = await getOrCreateBrowserDeviceKeys();
      const load = bindBrowserCallDeviceKey(scope, 'mp_dk_00000000000000000000000001', lifetime.signal, signer.sign);
      const key = await load();
      const peer = await crypto.subtle.generateKey('X25519', false, ['deriveBits']);
      const remote = new Uint8Array(await crypto.subtle.exportKey('raw', peer.publicKey));
      const local = await crypto.subtle.importKey('raw', key.publicKey, 'X25519', false, []);
      const expected = new Uint8Array(await crypto.subtle.deriveBits({ name: 'X25519', public: local }, peer.privateKey, 256));
      const actual = new Uint8Array(await key.deriveBits(remote));
      const agreement = actual.length === 32 && actual.every((byte, index) => byte === expected[index]);
      actual.fill(0);
      expected.fill(0);
      const modifiedPublicKey = key.publicKey;
      modifiedPublicKey.fill(0);
      lifetime.abort();
      const outcome = (operation) => operation.then(() => 'completed', (error) => error.name);
      return { publicKey: [...key.publicKey], agreement,
        loadAfterLogout: await outcome(load()), deriveAfterLogout: await outcome(key.deriveBits(remote)),
        proveAfterLogout: await outcome(key.prove('1', '1893456000')) };
    }, scope);
    assert.equal(first.publicKey.length, 32);
    assert.deepEqual(first.provenPublicKey, first.publicKey);
    assert.deepEqual(restored.publicKey, first.publicKey);
    assert.equal(restored.agreement, true);
    assert.equal(restored.loadAfterLogout, 'AbortError');
    assert.equal(restored.deriveAfterLogout, 'AbortError');
    assert.equal(restored.proveAfterLogout, 'AbortError');
  });
});

test('should share a call key across tabs only for the same app account and bound device', { timeout: 30000 }, async () => {
  await withDeviceBrowser(async (context, origin) => {
    const scope = { appId: '901', userId: '9007199254740993', deviceRef: 'dev_9007199254740995' };
    const pages = await Promise.all([context.newPage(), context.newPage()]);
    await Promise.all(pages.map((page) => page.goto(origin)));
    const twins = await Promise.all(pages.map((page) => page.evaluate(async (scope) => {
      const { bindBrowserCallDeviceKey } = await import('/src/sdk/browserCallDeviceKey.ts');
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const { signer } = await getOrCreateBrowserDeviceKeys();
      const load = bindBrowserCallDeviceKey(scope, 'mp_dk_original', new AbortController().signal, signer.sign);
      const [one, two] = await Promise.all([load(), load()]);
      return [[...one.publicKey], [...two.publicKey]];
    }, scope)));
    assert.deepEqual(twins, [[twins[0][0], twins[0][0]], [twins[0][0], twins[0][0]]]);

    const otherKeys = await pages[0].evaluate(async (scope) => {
      const { bindBrowserCallDeviceKey } = await import('/src/sdk/browserCallDeviceKey.ts');
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const { signer } = await getOrCreateBrowserDeviceKeys();
      const distinct = [
        [{ ...scope, appId: '902' }, 'mp_dk_original'],
        [{ ...scope, userId: '9007199254740994' }, 'mp_dk_original'],
        [{ ...scope, deviceRef: 'dev_9007199254740996' }, 'mp_dk_original'],
        [scope, 'mp_dk_replaced'],
      ];
      const pageKeys = [];
      for (const [scope, ref] of distinct) {
        const key = await bindBrowserCallDeviceKey(scope, ref, new AbortController().signal, signer.sign)();
        pageKeys.push([...key.publicKey]);
      }
      return pageKeys;
    }, scope);
    assert.equal(new Set([twins[0][0], ...otherKeys].map((key) => key.join(','))).size, 5);
  });
});

test('should reject a tampered or transplanted call device key without silently overwriting it', { timeout: 30000 }, async () => {
  await withDeviceBrowser(async (context, origin) => {
    const page = await context.newPage();
    await page.goto(origin);
    const checks = await page.evaluate(async () => {
      const { bindBrowserCallDeviceKey } = await import('/src/sdk/browserCallDeviceKey.ts');
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const { signer } = await getOrCreateBrowserDeviceKeys();
      const one = { appId: '901', userId: '9007199254740993', deviceRef: 'dev_9007199254740995' };
      const two = { ...one, userId: '9007199254740994' };
      const three = { ...one, userId: '9007199254740995' };
      const ref = 'mp_dk_original';
      const load = (scope) => bindBrowserCallDeviceKey(scope, ref, new AbortController().signal, signer.sign)();
      await load(one);
      const database = await new Promise((resolve, reject) => {
        const request = indexedDB.open('mp-im-browser-call-device-v1');
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      });
      try {
        const id = ({ appId, userId, deviceRef }) => JSON.stringify([appId, userId, deviceRef, ref]);
        await new Promise((resolve, reject) => {
          const write = database.transaction('keys', 'readwrite');
          const store = write.objectStore('keys');
          const request = store.get(id(one));
          request.onsuccess = () => {
            const original = request.result;
            store.add(original, id(two));
            store.add(null, id(three));
            const alteredPublicKey = original.publicKey.slice(0);
            new Uint8Array(alteredPublicKey)[0] ^= 1;
            store.put({ ...original, publicKey: alteredPublicKey }, id(one));
          };
          write.oncomplete = resolve;
          write.onabort = () => reject(write.error);
        });
        const outcome = (scope) => load(scope).then(() => 'replaced', (error) => error.name);
        return { tampered: await outcome(one), transplanted: await outcome(two), malformed: await outcome(three), retry: await outcome(one) };
      } finally { database.close(); }
    });
    assert.deepEqual(checks, { tampered: 'OperationError', transplanted: 'OperationError', malformed: 'Error', retry: 'OperationError' });
  });
});

test('should_share_one_device_when_two_tabs_initialize_concurrently_and_keep_persisted_noise_after_local_clear', { timeout: 30000 }, async () => {
  await withDeviceBrowser(async (context, origin) => {
    const pages = await Promise.all([context.newPage(), context.newPage()]);
    await Promise.all(pages.map((page) => page.goto(origin)));
    const identities = await Promise.all(pages.map((page) => page.evaluate(async () => {
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const keys = await getOrCreateBrowserDeviceKeys();
      return { id: keys.deviceId, publicKey: [...keys.signer.publicKey], noise: [...keys.noisePrivateKey] };
    })));
    assert.deepEqual(identities[0], identities[1]);
    const reloaded = await pages[0].evaluate(async () => {
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const keys = await getOrCreateBrowserDeviceKeys();
      keys.noisePrivateKey.fill(0);
      const restored = await getOrCreateBrowserDeviceKeys();
      return [...restored.noisePrivateKey];
    });
    assert.deepEqual(reloaded, identities[0].noise);
  });
});
