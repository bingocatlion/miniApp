import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { withLocalBrowserRuntime } from './local-browser-fixture.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';

test('should_negotiate_real_platform_wire2_for_each_native_browser_account', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const modulePath = fileURLToPath(new URL('../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js', import.meta.url));
    for (const user of runtime.receipt.users) {
      const context = await browser.newContext();
      try {
        const page = await context.newPage();
        await page.goto(webOrigin);
        const result = await page.evaluate(async ({ user, appRef, moduleUrl }) => {
          const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
          const { HttpAuthDeviceSessionHost } = await import('/src/auth/httpAuthDeviceSessionHost.ts');
          const { loginWithNativeAccount, logoutNativeAccount } = await import('/src/auth/identityHost.ts');
          const identity = await getOrCreateBrowserDeviceKeys();
          const host = new HttpAuthDeviceSessionHost();
          const session = await loginWithNativeAccount(host, identity, { loginId: user.login_id, password: user.password,
            device: { id: identity.deviceId, platform: 'web', sdkVersion: '0.1.0' } });
          const wasm = await import(moduleUrl);
          await wasm.default();
          const auth = new wasm.AuthManager(location.origin);
          const client = new wasm.MessagingClient(location.origin, auth);
          let signatures = 0;
          try {
            await client.configureProtocolRuntimeFromPlatform(location.origin, appRef, session.deviceSession, undefined,
              session.noisePrivateKey, async (input) => { signatures++; return identity.signer.sign(input); }, wasm.ImEncryption.Plain);
            return { userRef: session.userRef, signatures, configured: true };
          } finally {
            await client.disconnect();
            client.free();
            auth.free();
            await logoutNativeAccount(host, session.deviceSession);
          }
        }, { user, appRef: runtime.receipt.host_ref, moduleUrl: `/@fs${modulePath}` });
        assert.deepEqual(result, { userRef: user.user_ref, signatures: 1, configured: true });
      } finally { await context.close(); }
    }
  }, { setupRuntime: startLocalGatewayRuntime });
});

// A client may read only its own negotiated account; global diagnostics are unsuitable for app state.
test('should_expose_confirmed_scope_only_on_its_own_connected_client_instance', { timeout: 120_000 }, async () => {
  let sql;
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const user = runtime.receipt.users[0];
    const page = await browser.newPage();
    await page.goto(webOrigin);
    const modulePath = fileURLToPath(new URL('../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js', import.meta.url));
    const result = await page.evaluate(async ({ user, appRef, moduleUrl }) => {
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const { HttpAuthDeviceSessionHost } = await import('/src/auth/httpAuthDeviceSessionHost.ts');
      const { loginWithNativeAccount, logoutNativeAccount } = await import('/src/auth/identityHost.ts');
      const identity = await getOrCreateBrowserDeviceKeys();
      const host = new HttpAuthDeviceSessionHost();
      const session = await loginWithNativeAccount(host, identity, { loginId: user.login_id, password: user.password,
        device: { id: identity.deviceId, platform: 'web', sdkVersion: '0.1.0' } });
      const wasm = await import(moduleUrl);
      await wasm.default();
      const auth = new wasm.AuthManager(location.origin);
      const connected = new wasm.MessagingClient(location.origin, auth);
      const untouched = new wasm.MessagingClient(location.origin, auth);
      try {
        await connected.configureProtocolRuntimeFromPlatform(location.origin, appRef, session.deviceSession, undefined,
          session.noisePrivateKey, (input) => identity.signer.sign(input), wasm.ImEncryption.Plain);
        const active = await connected.getConfirmedImScope();
        const other = await untouched.getConfirmedImScope();
        await connected.disconnect();
        const closed = await connected.getConfirmedImScope();
        return { active, other, closed };
      } finally {
        await connected.disconnect();
        connected.free(); untouched.free(); auth.free();
        await logoutNativeAccount(host, session.deviceSession);
      }
    }, { user, appRef: runtime.receipt.host_ref, moduleUrl: `/@fs${modulePath}` });
    const expectedUser = await sql(`SELECT m.im_user_id::text FROM mp_im.user_map m JOIN mp_auth.mp_user u ON u.id=m.mp_user_id WHERE u.user_ref='${user.user_ref}';`);
    assert.notEqual(result.active, null);
    assert.equal(result.active.appId, String(runtime.receipt.app_id));
    assert.equal(result.active.userId, expectedUser);
    assert.match(result.active.deviceRef, /^dev_[1-9][0-9]*$/);
    assert.equal(result.other, null);
    assert.equal(result.closed, null);
  }, { setupRuntime: async (options) => { sql = options.sql; return startLocalGatewayRuntime(options); } });
});

test('should_search_registered_public_users_through_the_independent_gateway', { timeout: 120_000 }, async () => {
  await withLocalBrowserRuntime(async ({ browser, webOrigin, runtime }) => {
    const page = await browser.newPage();
    await page.goto(webOrigin);
    const modulePath = fileURLToPath(new URL('../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js', import.meta.url));
    const result = await page.evaluate(async ({ user, appRef, moduleUrl }) => {
      const { getOrCreateBrowserDeviceKeys } = await import('/src/auth/storedDeviceKeys.ts');
      const { HttpAuthDeviceSessionHost } = await import('/src/auth/httpAuthDeviceSessionHost.ts');
      const { loginWithNativeAccount, logoutNativeAccount } = await import('/src/auth/identityHost.ts');
      const identity = await getOrCreateBrowserDeviceKeys();
      const host = new HttpAuthDeviceSessionHost();
      const session = await loginWithNativeAccount(host, identity, { loginId: user.login_id, password: user.password,
        device: { id: identity.deviceId, platform: 'web', sdkVersion: '0.1.0' } });
      const wasm = await import(moduleUrl);
      await wasm.default();
      const auth = new wasm.AuthManager(location.origin);
      const client = new wasm.MessagingClient(location.origin, auth);
      try {
        await client.configureProtocolRuntimeFromPlatform(location.origin, appRef, session.deviceSession, undefined,
          session.noisePrivateKey, (input) => identity.signer.sign(input), wasm.ImEncryption.Plain);
        // Retain the existing public RPC entry as a compatibility contract alongside the scoped new API.
        try {
          const legacy = await client.contacts_search('Alice',20);
          const scope = await client.getConfirmedImScope();
          const scoped = await client.searchImUsers('Alice',20);
          const profile = await client.getImUserProfile(scope.userId);
          const unused = new wasm.MessagingClient(location.origin,auth);
          let other;
          try { await unused.searchImUsers('Alice',20); other='unexpected success'; }
          catch (error) { other=error.kind; }
          finally { unused.free(); }
          await client.disconnect();
          let closed;
          try { await client.getImUserProfile(scope.userId); closed='unexpected success'; }
          catch (error) { closed=error.kind; }
          return { ...legacy, scoped, profile, scope, other, closed };
        }
        catch (error) { return { rpcFailure: { kind: typeof error?.kind === 'string' ? error.kind : 'unknown', code: typeof error?.code === 'number' ? error.code : null } }; }
      } finally {
        await client.disconnect(); client.free(); auth.free();
        await logoutNativeAccount(host,session.deviceSession);
      }
    }, { user: runtime.receipt.users[0], appRef: runtime.receipt.host_ref, moduleUrl: `/@fs${modulePath}` });
    assert.equal(result.rpcFailure,undefined,JSON.stringify(result.rpcFailure));
    assert.equal(result.users.length,1);
    assert.equal(result.users[0].first_name,'alice');
    assert.match(result.users[0].username,/^(?=.*[a-z])(?=.*[0-9])[a-z0-9]{16}$/);
    assert.equal(result.users[0].phone,null);
    assert.equal(result.other,'NotReady');
    assert.equal(result.closed,'NotReady');
    assert.deepEqual(Object.keys(result.profile).sort(),['displayName','userId','username']);
    assert.deepEqual(result.scoped,[result.profile]);
    assert.equal(result.profile.userId,result.scope.userId);
    assert.equal(typeof result.profile.userId,'string');
    assert.equal(result.profile.displayName,'alice');
    assert.equal(result.profile.username,result.users[0].username);
  }, { setupRuntime: startLocalGatewayRuntime });
});
