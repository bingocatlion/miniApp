import { afterEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import { HttpAuthDeviceSessionHost } from './httpAuthDeviceSessionHost';

describe('HttpAuthDeviceSessionHost', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('should reject browser-normalized origins and accept a custom same-origin Auth path prefix', async () => {
    const fetchMock = vi.fn(async () => Response.json({ userRef: 'fixture-user' }));
    vi.stubGlobal('fetch', fetchMock);
    for (const prefix of [String.raw`/\foreign.invalid/auth`, '/\t/foreign.invalid/auth', '/api/im-auth?redirect=ignored', '/api/im-auth#route']) {
      expect(() => new HttpAuthDeviceSessionHost(prefix)).toThrow('identity host must use a same-origin path');
    }
    expect(fetchMock).not.toHaveBeenCalled();
    const host = new HttpAuthDeviceSessionHost('/alternate/im-auth/');
    await host.loginNative({ deviceSession: 'fixture-device', loginId: 'fixture-account', password: 'fixture-password' });
    expect(fetchMock).toHaveBeenCalledExactlyOnceWith('/alternate/im-auth/sessions/native-login',
      expect.objectContaining({ mode: 'same-origin', credentials: 'same-origin' }));
  });

  it('should record login timings and results with a shared opaque scope and no Auth data', async () => {
    const debug = vi.spyOn(console, 'debug').mockImplementation(() => {});
    onTestFinished(() => debug.mockRestore());
    const request = vi.fn()
      .mockResolvedValueOnce(Response.json({ userRef: 'private-result-identity' }))
      .mockResolvedValueOnce(Response.json({ error: 'private-response-detail' }, { status: 401 }));
    vi.stubGlobal('fetch', request);
    const host = new HttpAuthDeviceSessionHost();
    const input = { deviceSession: 'private-device-session', loginId: 'private-login-id', password: 'private-password' };

    await expect(host.loginNative(input)).resolves.toEqual({ userRef: 'private-result-identity' });
    await expect(host.loginNativeWithOtp({ deviceSession: input.deviceSession, loginId: input.loginId, otp: 'private-otp' }))
      .rejects.toMatchObject({ status: 401 });

    const entries = debug.mock.calls.filter(([name]) => name === 'im_operation').map(([, data]) => data);
    expect(entries).toEqual([
      { operation: 'login', outcome: 'succeeded', elapsedMs: expect.any(Number), scopeId: expect.any(String), requestId: expect.any(String) },
      { operation: 'login', outcome: 'rejected', elapsedMs: expect.any(Number), scopeId: expect.any(String), requestId: expect.any(String) },
    ]);
    expect(entries[0].scopeId).toBe(entries[1].scopeId);
    expect(entries[0].requestId).not.toBe(entries[1].requestId);
    expect(entries.every(({ elapsedMs }) => elapsedMs >= 0)).toBe(true);
    expect(JSON.stringify(debug.mock.calls)).not.toContain('private-');
  });

  it('should stop a password login with a stalled response body without resending credentials', async () => {
    vi.useFakeTimers();
    onTestFinished(() => { vi.useRealTimers(); });
    const fetchMock = vi.fn(async (_path: string, options?: RequestInit) => ({
      ok: true,
      status: 200,
      json: () => new Promise((_, reject) => {
        options?.signal?.addEventListener('abort', () => reject(options.signal?.reason), { once: true });
      }),
    }));
    vi.stubGlobal('fetch', fetchMock);
    const host = new HttpAuthDeviceSessionHost();
    const results: unknown[] = [];
    void host.loginNative({ deviceSession: 'fixture-device', loginId: 'alice', password: 'fixture-password' })
      .then((value) => results.push(value), (error) => results.push(error));

    await vi.advanceTimersByTimeAsync(9_999);
    expect(results).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(results).toEqual([expect.objectContaining({ name: 'TimeoutError' })]);
    expect(fetchMock).toHaveBeenCalledOnce();
  });

  it.each([{}, null, { userRef: null }, { userRef: '' }, { userRef: ' ' }, { userRef: 42 }])(
    'should treat a successful password response with an unusable login receipt as interrupted: %j', async (body) => {
      const fetchMock = vi.fn(async () => Response.json(body));
      vi.stubGlobal('fetch', fetchMock);

      await expect(new HttpAuthDeviceSessionHost().loginNative({
        deviceSession: 'fixture-device', loginId: 'alice', password: 'fixture-password',
      })).rejects.toMatchObject({ name: 'AuthLoginReceiptInterrupted', message: '身份服务响应中断，请重试。' });
      expect(fetchMock).toHaveBeenCalledOnce();
    },
  );

  it('should_read_only_the_live_device_identity_without_renewing_credentials', async () => {
    const inspection = {deviceKeyRef:'device-ref',userRef:'mp_usr_one',expiresAt:'2026-12-03T00:00:00.000Z'};
    const request = vi.fn(async () => Response.json(inspection));
    vi.stubGlobal('fetch', request);
    expect(await new HttpAuthDeviceSessionHost().inspectNativeSession('mpdv_one')).toEqual(inspection);
    expect(request).toHaveBeenCalledWith('/api/im-auth/sessions/inspect', expect.objectContaining({
      method:'POST',credentials:'same-origin',cache:'no-store',body:JSON.stringify({deviceSession:'mpdv_one'}),
    }));
  });

  it('should_report_explicit_auth_revocation_as_inactive_instead_of_a_transport_error', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => Response.json({error:'token revoked'},{status:401})));
    await expect(new HttpAuthDeviceSessionHost().inspectNativeSession('mpdv_one')).resolves.toBeNull();
  });

  it('should_preserve_the_unauthorized_status_even_when_the_error_body_is_json_null', async () => {
    vi.stubGlobal('fetch',vi.fn(async()=>Response.json(null,{status:401})));
    await expect(new HttpAuthDeviceSessionHost().inspectNativeSession('mpdv_one')).resolves.toBeNull();
  });

  it('should recognize a session inspection 401 immediately and release its unfinished body', async () => {
    vi.useFakeTimers();
    onTestFinished(() => { vi.useRealTimers(); });
    const cancel = vi.fn();
    const body = new ReadableStream({
      start(controller) { controller.enqueue(new TextEncoder().encode('{"error":')); },
      cancel,
    });
    vi.stubGlobal('fetch', vi.fn(async () => new Response(body, { status: 401 })));
    const results: unknown[] = [];
    void new HttpAuthDeviceSessionHost().inspectNativeSession('mpdv_one').then(
      (value) => results.push(value), (error) => results.push(error),
    );

    await vi.advanceTimersByTimeAsync(0);
    expect(results).toEqual([null]);
    expect(cancel).toHaveBeenCalledOnce();
  });

  it('should_preserve_the_absent_user_binding_in_a_valid_device_only_auth_session', async () => {
    const deviceOnly = {deviceKeyRef:'device-ref',expiresAt:'2026-12-03T00:00:00.000Z'};
    vi.stubGlobal('fetch',vi.fn(async()=>Response.json(deviceOnly)));
    await expect(new HttpAuthDeviceSessionHost().inspectNativeSession('mpdv_one')).resolves.toEqual(deviceOnly);
  });

  it.each([null, {}, {userRef:'mp_usr_one'}, {deviceKeyRef:'ref',userRef:'',expiresAt:'2026-12-03'},
    {deviceKeyRef:'ref',userRef:'mp_usr_one',expiresAt:'invalid'}])('should_reject_a_malformed_success_without_classifying_it_as_revocation: %j', async (body) => {
    vi.stubGlobal('fetch', vi.fn(async () => Response.json(body)));
    await expect(new HttpAuthDeviceSessionHost().inspectNativeSession('mpdv_one')).rejects.toThrow('Auth session inspection is invalid');
  });

  it.each([403,429,500,502])('should_keep_non_revocation_http_failures_distinct_from_expiry: %i', async (status) => {
    vi.stubGlobal('fetch',vi.fn(async()=>Response.json({error:'temporarily unavailable'},{status})));
    await expect(new HttpAuthDeviceSessionHost().inspectNativeSession('mpdv_one')).rejects.toMatchObject({status,message:'temporarily unavailable'});
  });

  it('should complete logout after losing the response when Auth confirms revocation', async () => {
    const fetchMock = vi.fn().mockRejectedValueOnce(new TypeError('connection closed'))
      .mockResolvedValueOnce(Response.json({ error: 'revoked' }, { status: 401 }));
    vi.stubGlobal('fetch', fetchMock);
    await expect(new HttpAuthDeviceSessionHost().logoutNative('mpdv_one')).resolves.toBeUndefined();
    expect(fetchMock.mock.calls.map(([path, request]) => [path, JSON.parse(request.body)])).toEqual([
      ['/api/im-auth/sessions/logout', { deviceSession: 'mpdv_one' }],
      ['/api/im-auth/sessions/inspect', { deviceSession: 'mpdv_one' }],
    ]);
  });

  it('should bound both current-browser logout and its reconciliation when response bodies stall', async () => {
    vi.useFakeTimers();
    onTestFinished(() => { vi.useRealTimers(); });
    const request = vi.fn(async (_path: string, options?: RequestInit) => ({
      ok: true,
      status: 200,
      json: () => new Promise((_, reject) => {
        options?.signal?.addEventListener('abort', () => reject(options.signal?.reason), { once: true });
      }),
    }));
    vi.stubGlobal('fetch', request);
    const observed = new HttpAuthDeviceSessionHost().logoutNative('mpdv_one').catch((error) => error);

    await vi.advanceTimersByTimeAsync(10_000);
    expect(request.mock.calls.map(([path, options]) => [path, JSON.parse(options?.body as string)])).toEqual([
      ['/api/im-auth/sessions/logout', { deviceSession: 'mpdv_one' }],
      ['/api/im-auth/sessions/inspect', { deviceSession: 'mpdv_one' }],
    ]);
    expect(request.mock.calls[0][1]?.signal?.aborted).toBe(true);
    expect(request.mock.calls[1][1]?.signal?.aborted).toBe(false);

    await vi.advanceTimersByTimeAsync(10_000);
    expect(request.mock.calls[1][1]?.signal?.aborted).toBe(true);
    expect(await observed).toMatchObject({ name: 'TimeoutError' });
  });

  it.each(['device logout', 'Web Push disable'] as const)('should time out %s after response headers arrived', async (operation) => {
    vi.useFakeTimers();
    onTestFinished(() => { vi.useRealTimers(); });
    const fetchMock = vi.fn(async (_url: string, options?: RequestInit) => ({
      ok: true,
      status: 200,
      json: () => new Promise((_, reject) => {
        options?.signal?.addEventListener('abort', () => reject(options.signal?.reason), { once: true });
      }),
    }));
    vi.stubGlobal('fetch', fetchMock);
    const host = new HttpAuthDeviceSessionHost();
    const pending = operation === 'device logout' ? host.logoutNativeDevice('mpdv_one', {
      deviceKeyRef: 'mp_dk_fixture', isCurrent: false, revision: '2026-12-04T08:00:00.123456Z',
    }) : host.browserPush('mpdv_one', { action: 'disable', version: '12345678-1234-4234-8234-123456789012' });
    expect(fetchMock.mock.calls[0][1]?.signal).toBeInstanceOf(AbortSignal);
    const rejection = expect(pending).rejects.toMatchObject({ name: 'TimeoutError' });
    await vi.advanceTimersByTimeAsync(10_000);
    await rejection;
    expect(fetchMock).toHaveBeenCalledOnce();
  });

  it.each([
    { deviceKeyRef: 'device-ref', userRef: 'mp_usr_one', expiresAt: '2099-01-01T00:00:00Z' },
    { error: 'inspection temporarily unavailable' },
  ])('should retain a retryable logout failure when the authority cannot confirm revocation: %j', async (inspection) => {
    const fetchMock = vi.fn().mockResolvedValueOnce(Response.json({ error: 'logout temporarily unavailable' }, { status: 502 }))
      .mockResolvedValueOnce(Response.json(inspection, { status: 'error' in inspection ? 503 : 200 }));
    vi.stubGlobal('fetch', fetchMock);
    await expect(new HttpAuthDeviceSessionHost().logoutNative('mpdv_one')).rejects.toMatchObject({ status: 502 });
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it('should_send_auth_operations_to_the_same_origin_host_adapter_without_caching', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(Response.json({ deviceKeyRef: 'ref/one' }))
      .mockResolvedValueOnce(Response.json({ challenge: 'AQ', issuer: 'https://auth.test' }))
      .mockResolvedValueOnce(Response.json({ deviceSession: 'mpdv_one', expiresIn: 10 }))
      .mockResolvedValueOnce(Response.json({ userRef: 'mp_usr_one' }))
      .mockResolvedValueOnce(Response.json({}));
    vi.stubGlobal('fetch', fetchMock);
    const host = new HttpAuthDeviceSessionHost('/api/im-auth');

    const device = await host.registerDevice(new Uint8Array([1, 2]), {
      id: 'browser-one', platform: 'web', sdkVersion: '0.1.0',
    });
    const challenge = await host.requestChallenge(device.deviceKeyRef);
    const session = await host.issueDeviceSession({
      deviceKeyRef: device.deviceKeyRef,
      challenge: challenge.challenge,
      signature: new Uint8Array([3, 4]),
    });
    const user = await host.loginNative({ deviceSession: session.deviceSession, loginId: 'alice', password: 'secret' });
    await host.logoutNative(session.deviceSession);

    expect(fetchMock.mock.calls.map(([url]) => url)).toEqual([
      '/api/im-auth/devices',
      '/api/im-auth/devices/ref%2Fone/challenge',
      '/api/im-auth/sessions',
      '/api/im-auth/sessions/native-login',
      '/api/im-auth/sessions/logout',
    ]);
    for (const [, request] of fetchMock.mock.calls) {
      expect(request).toMatchObject({ credentials: 'same-origin', cache: 'no-store' });
    }
    expect(JSON.parse(fetchMock.mock.calls[3][1].body as string)).toEqual({
      deviceSession: 'mpdv_one', loginId: 'alice', password: 'secret',
    });
    expect(user).toEqual({ userRef: 'mp_usr_one' });
  });

  it('should_surface_host_errors_without_returning_an_empty_success', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(
      Response.json({ error: 'invalid credentials' }, { status: 401 }),
    ));
    const host = new HttpAuthDeviceSessionHost('/api/im-auth');

    await expect(host.loginNative({ deviceSession: 'mpdv_one', loginId: 'alice', password: 'wrong' }))
      .rejects.toThrow('invalid credentials');
  });
});
