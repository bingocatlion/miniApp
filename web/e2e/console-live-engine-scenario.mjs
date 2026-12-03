import { createConsoleSession } from '../packages/console-sdk-adapter/src/session.ts';

/** Opens the same generated SDK and session adapter in either browser engine. */
async function open(config, mount, grant) {
  let access = grant.access_token;
  let refresh = grant.refresh_token;
  let loggedOut = 0;
  const clear = () => { access = refresh = null; };
  const client = await createConsoleSession({
    surface: config.surface, engine: config.engine, baseUrl: location.origin + '/' + mount,
    wasmAssetBase: location.origin + '/wasm/', getAccessToken: () => access, getRefreshToken: () => refresh,
    clear, saveRotation(tokens) { access = tokens.accessToken; refresh = tokens.refreshToken; },
    onLogout() { loggedOut++; clear(); }
  })();
  return { ...client, loggedOut: () => loggedOut };
}

/** Runs isolation, refresh and revocation checks with credentials issued by two real instances. */
export async function runMatrixCell(config) {
  const primary = await open(config, 'primary', config.primary);
  const secondary = await open(config, 'secondary', config.secondary);
  const wrong = await open(config, 'wrong', config.otherAudience);
  const read = (client, step, probe) => client.flat(() => client.api.auth.userInfo(undefined, { query: { step, probe } }));
  try {
    const warm = await Promise.all([read(primary, 'warm'), read(secondary, 'warm')]);
    const reads = Array.from({ length: 20 }, (_, probe) => read(primary, 'concurrent', probe));
    const independent = read(secondary, 'isolated');
    const [replays, isolated, rejected] = await Promise.all([Promise.all(reads), independent, read(wrong, 'audience')]);
    const engines = [primary, secondary, wrong].map(client => client.sdk.readiness().engine);
    const realtime = [primary, secondary, wrong].some(client => client.sdk.realtime !== undefined);
    await primary.api.auth.logout({});
    const timeout = await secondary.flat(() => secondary.api.auth.logout({}, { timeoutMs: 500 }));
    const revoked = await read(primary, 'revoked');
    return {
      warm, replays, isolated, audienceCode: rejected.error?.code, revokedCode: revoked.error?.code,
      audienceLogouts: wrong.loggedOut(), revokedLogouts: primary.loggedOut(), timeoutCode: timeout.error?.code, engines, realtime,
      databases: await indexedDB.databases()
    };
  } finally {
    await Promise.all([primary, secondary, wrong].map(client => client.sdk.dispose()));
  }
}
