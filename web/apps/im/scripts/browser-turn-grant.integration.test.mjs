import assert from 'node:assert/strict';
import path from 'node:path';
import { test } from 'node:test';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { installLocalDeviceCertificateIssuer, startLocalGatewayRuntime } from './local-gateway-runtime.mjs';
import { withLoopbackTurn } from './local-turn-runtime.mjs';
import { credentialProxy, enroll, runProbe } from './native-group-fixture.mjs';

/** Publishes the fixture issuer's verification key in this test's isolated database. */
async function startMailboxGateway(options) {
  await installLocalDeviceCertificateIssuer(options.runtime, options.sql);
  return startLocalGatewayRuntime(options);
}

test('should allocate a browser relay using the configuration granted to a real Wire2 device', {
  timeout: 75_000,
}, async (t) => {
  const probe = process.env.IM_NATIVE_TURN_PROBE_BIN;
  assert.ok(probe, 'Set IM_NATIVE_TURN_PROBE_BIN to the native wire2_turn_grant_native example');
  await withLoopbackTurn(async (turn) => {
    await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime, additional }) => {
      const proxy = await credentialProxy(runtime);
      let receipt;
      try {
        const device = await enroll(runtime, runtime.receipt.users[0]);
        receipt = await runProbe(probe, {
          ...device, auth_proxy: proxy.origin, app_ref: runtime.receipt.host_ref,
          gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
          turn_url: turn.turnUrls[0], turn_username: turn.turnUsername, turn_credential: turn.turnCredential,
        }, path.join(runtime.directory, 'gateway-cert.pem'), 'wire2-turn-grant');
      } finally { await proxy.stop(); }
      assert.equal(receipt.configurationMatched, true);
      assert.ok(receipt.expiresAt > Date.now() && receipt.expiresAt <= Date.now() + 61_000);

      const page = await browser.newPage();
      await page.goto(webOrigin);
      const relayCandidate = await page.evaluate(async (grant) => {
        const { BrowserRelayMedia } = await import('/src/sdk/browserRelayMedia.ts');
        let media;
        let timer;
        const canvas = document.createElement('canvas');
        const stream = canvas.captureStream(1);
        try {
          const candidate = new Promise((resolve) => {
            timer = setTimeout(() => resolve(false), 7000);
            media = new BrowserRelayMedia(grant, {
              onCandidate: ({ candidate }) => resolve(/ typ relay(?: |$)/.test(candidate ?? '')),
              onTrack() {},
            });
          });
          await media.createOffer(stream);
          return await candidate;
        } finally {
          clearTimeout(timer);
          media?.close();
          for (const track of stream.getTracks()) track.stop();
        }
      }, { ...turn, expiresAt: receipt.expiresAt });
      assert.equal(relayCandidate, true, 'The browser must obtain a relay candidate from Coturn');
      t.diagnostic(JSON.stringify({ gatewayConfigurationMatched: true, relayCandidate, browser: browser.version() }));
    }, { browserEngine: process.env.MP_BROWSER_ENGINE, setupRuntime: (options) => startLocalGatewayRuntime({ ...options, turn }) });
  });
});

test('should pull a real offline Wire2 offer and confirm it only on the enrolled device', {
  timeout: 75_000,
}, async (t) => {
  const probe = process.env.IM_NATIVE_TURN_PROBE_BIN;
  assert.ok(probe, 'Set IM_NATIVE_TURN_PROBE_BIN to the native wire2_turn_grant_native example');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const [sender, recipient] = runtime.receipt.users;
      const sending = await enroll(runtime, sender);
      const receiving = await enroll(runtime, recipient);
      const otherDevice = await enroll(runtime, recipient);
      const receipt = await runProbe(probe, {
        ...sending, auth_proxy: proxy.origin, app_ref: runtime.receipt.host_ref,
        gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        mailbox_receiver: receiving, mailbox_other_device: otherDevice,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'wire2-p2p-mailbox');
      assert.deepEqual(receipt, {
        probe: 'wire2-p2p-mailbox', offlineOffer: true, redelivery: true,
        deviceIsolated: true, confirmationIdempotent: true,
        answerAndIceRecovered: true, retiredHandleRejected: true, terminalStateRecovered: true,
        distinctIceRecovered: 2, iceRetryDeduplicated: true, iceAcknowledgedIndependently: true,
        wrongMailboxDeviceRejected: true,
        rejectedStateRecovered: true,
        siblingDeviceAnswerDenied: true, crossApplicationDenied: true,
        mailboxCallEventsDecoded: true, retiredBatchDecodingDenied: true,
      });
      t.diagnostic(JSON.stringify(receipt));
    } finally { await proxy.stop(); }
  }, { setupRuntime: startMailboxGateway });
});

test('should stream online Wire2 call events only to the selected device', { timeout: 75_000 }, async (t) => {
  const probe = process.env.IM_NATIVE_TURN_PROBE_BIN;
  assert.ok(probe, 'Set IM_NATIVE_TURN_PROBE_BIN to the native wire2_turn_grant_native example');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const [sender, recipient] = runtime.receipt.users;
      const sending = await enroll(runtime, sender);
      const receiving = await enroll(runtime, recipient);
      const other = await enroll(runtime, recipient);
      const receipt = await runProbe(probe, {
        ...sending, auth_proxy: proxy.origin, app_ref: runtime.receipt.host_ref,
        gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        mailbox_receiver: receiving, mailbox_other_device: other, verify_online_calls: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'wire2-p2p-call-online');
      assert.deepEqual(receipt, {
        probe: 'wire2-p2p-call-online', onlineOffer: true, onlineAnswer: true, onlineIce: true,
        terminalMirrored: true, siblingIsolated: true, retiredStreamRejected: true, signalsDidNotFallback: true,
      });
      t.diagnostic(JSON.stringify(receipt));
    } finally { await proxy.stop(); }
  }, { setupRuntime: startMailboxGateway });
});

test('should register a certified relay-only call endpoint and invite the discovered device', { timeout: 75_000 }, async (t) => {
  const probe = process.env.IM_NATIVE_TURN_PROBE_BIN;
  assert.ok(probe, 'Set IM_NATIVE_TURN_PROBE_BIN to the native wire2_turn_grant_native example');
  await withLocalBrowserRuntime(async ({ runtime, additional }) => {
    const proxy = await credentialProxy(runtime);
    try {
      const [sender, recipient] = runtime.receipt.users;
      const sending = await enroll(runtime, sender);
      const receiving = await enroll(runtime, recipient);
      const other = await enroll(runtime, recipient);
      const receipt = await runProbe(probe, {
        ...sending, auth_proxy: proxy.origin, app_ref: runtime.receipt.host_ref,
        gateway: additional.origin.replace('https:', 'wss:') + '/ws/integrated',
        mailbox_receiver: receiving, mailbox_other_device: other, verify_relay_registry: true,
      }, path.join(runtime.directory, 'gateway-cert.pem'), 'wire2-p2p-call-registry');
      assert.deepEqual(receipt, {
        probe: 'wire2-p2p-call-registry', relayRegistration: true, deviceChoice: true,
        wrongDeviceProofDenied: true, obsoleteWithdrawalSafe: true,
        chosenPeerReceivedOffer: true, withdrawalVisible: true,
      });
      t.diagnostic(JSON.stringify(receipt));
    } finally { await proxy.stop(); }
  }, { setupRuntime: startMailboxGateway });
});
