import { randomBytes, randomUUID } from 'node:crypto';
import { authenticatorCodeAtStep } from '../console-authenticator.mjs';

const minute = 60_000;
const minPasswordChars = 6;
const policies = {
  dev: { access: 3600, refresh: 7 * 24 * 60 * minute, idle: Infinity, sessions: 10 },
  tenant: { access: 3600, refresh: 12 * 60 * minute, idle: 120 * minute, sessions: 5 },
  admin: { access: 1800, refresh: 8 * 60 * minute, idle: 30 * minute, sessions: 2 }
};
const restrictedMethods = new Set(['auth.user_info', 'auth.logout', 'auth.mfa.enroll', 'auth.mfa.verify', 'auth.mfa.disable']);
const fixtures = [
  ['dev', 'dev@fixture.invalid', 'DeveloperViewer', 'dev.orgs.list'],
  ['tenant', 'tenant', 'TenantAuditor', 'tenant.inbox.list'],
  ['admin', 'ops', 'PlatformAdmin', 'admin.inbox.list']
];

/** Builds a resolved test account with the profile fields used by the frontend. */
function account(surface, login, username, role, permission, id, password, locale = 'en-US') {
  return {
    surface, login, password, mandatoryMfa: surface === 'admin', verified: true,
    profile: {
      user_ref: `mp_usr_${String(id).padStart(26, '0')}`, username, roles: [role],
      buttons: [permission], locale, home_path: '/home', orgs: []
    }
  };
}

/** Holds fixture-only authentication state for one loopback server. */
export function createMockAuth(now) {
  const accounts = new Map(fixtures.map(([surface, login, role, permission], i) =>
    [`${surface}:${login}`, account(surface, login, login, role, permission, i + 1, 'console-mock-only')]));
  const sessions = new Set();
  const access = new Map();
  const refresh = new Map();
  const challenges = new Map();
  const emails = new Map();

  /** Mints a short-lived access grant and invalidates the session's previous access grant. */
  function issueAccess(session) {
    access.delete(session.accessToken);
    const token = `mock-access-${randomUUID()}`;
    const expires_in = policies[session.account.surface].access;
    session.accessToken = token;
    access.set(token, { session, expires: now() + expires_in * 1000 });
    return { access_token: token, expires_in };
  }

  /** Rotates a refresh grant while retaining its association for reuse detection. */
  function issueGrant(session) {
    session.refreshToken = `mpcr_${randomBytes(32).toString('base64url')}`;
    refresh.set(session.refreshToken, session);
    session.refreshed = now();
    return { ...issueAccess(session), refresh_token: session.refreshToken, user: session.account.profile.user_ref };
  }

  /** Starts a new session and revokes the oldest session once the audience limit is reached. */
  function signIn(user, mfa = false) {
    const active = [...sessions].filter(session => session.account === user && !session.revoked);
    if (active.length >= policies[user.surface].sessions) active[0].revoked = true;
    const session = { account: user, issued: now(), mfa, revoked: false };
    sessions.add(session);
    return issueGrant(session);
  }

  /** Creates a one-use login or enrollment challenge for the selected audience. */
  function challenge(user, props = {}) {
    const id = randomUUID();
    challenges.set(id, { user, until: now() + 5 * minute, failed: 0, ...props });
    return id;
  }

  /** Compares a fixture TOTP with the current step or either adjacent step. */
  function acceptsTotp(uri, value) {
    if (!uri || typeof value !== 'string' || !/^\d{6}$/.test(value)) return false;
    const step = Math.floor(now() / 30_000);
    return [-1, 0, 1].some(offset => step + offset >= 0 && authenticatorCodeAtStep(uri, step + offset) === value);
  }

  /** Sets up the fixture authenticator and recovery codes without using any external service. */
  function enroll(session) {
    const user = session.account;
    if (user.otpUri) return { code: 1103 };
    const uri = new URL(`otpauth://totp/ConsoleMock:${encodeURIComponent(user.login)}`);
    uri.searchParams.set('issuer', 'ConsoleMock');
    uri.searchParams.set('secret', 'JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP');
    const codes = Array.from({ length: 10 }, () => randomBytes(6).toString('hex'));
    const id = challenge(user, { session, uri: uri.href, codes, until: now() + 10 * minute });
    return { data: { challenge_id: id, otpauth_uri: uri.href, recovery_codes: codes, expires_in: 600 } };
  }

  /** Upgrades a matching enrollment session or completes an anonymous login challenge. */
  function verify(surface, body, bearer) {
    const pending = challenges.get(body.challenge_id);
    if (!pending || pending.user.surface !== surface || now() >= pending.until) return { code: 1104 };
    const user = pending.user;
    if (pending.session) {
      const grant = access.get(bearer);
      if (grant?.session !== pending.session || pending.session.revoked) return { code: 1102 };
      if (now() >= grant.expires) return { code: 1101 };
    } else if (bearer) {
      return { code: 1102 };
    }
    const verified = acceptsTotp(pending.uri ?? user.otpUri, body.totp)
      || (!pending.session && user.recovery?.delete(body.recovery_code));
    if (!verified) {
      if (++pending.failed >= 5) challenges.delete(body.challenge_id);
      return { code: 1104, details: { challenge_id: body.challenge_id } };
    }
    challenges.delete(body.challenge_id);
    if (!pending.session) return { data: signIn(user, true) };
    user.otpUri = pending.uri;
    user.recovery = new Set(pending.codes);
    pending.session.mfa = true;
    return { data: issueAccess(pending.session) };
  }

  /** Checks a refresh grant's audience, family and absolute or idle expiry. */
  function rotate(surface, token) {
    const session = refresh.get(token);
    if (!session || session.account.surface !== surface || session.revoked) return { code: 1102 };
    if (token !== session.refreshToken) {
      session.revoked = true;
      return { code: 1102 };
    }
    const policy = policies[surface];
    if (now() - session.issued >= policy.refresh || now() - session.refreshed >= policy.idle) {
      return { code: 1101 };
    }
    if (session.account.mandatoryMfa && !session.mfa) return { code: 1103 };
    return { data: issueGrant(session) };
  }

  /** Creates a local developer fixture and a one-use email verification token. */
  function register(body) {
    const { email, password, display_name, locale } = body;
    if (![email, password, display_name, locale].every(value => typeof value === 'string' && value.trim())) return { code: 1001 };
    const key = `dev:${email}`;
    if (accounts.has(key)) return { code: 1201 };
    const user = account('dev', email, display_name, 'DeveloperViewer', 'dev.orgs.list', accounts.size + 1, password, locale);
    user.verified = false;
    accounts.set(key, user);
    emails.set(`mock-email:${email}`, user);
    return { data: {} };
  }

  /** Routes public authentication operations and guards the signed-in console methods. */
  return function dispatch(id, surface, body, bearer) {
    if (id === 'auth.login') {
      const user = accounts.get(`${surface}:${body.username}`);
      if (!user?.verified || user.password !== body.password) return { code: 1100 };
      if (user.otpUri && !acceptsTotp(user.otpUri, body.totp)) {
        return { code: 1104, details: { challenge_id: challenge(user) } };
      }
      return { data: signIn(user, Boolean(user.otpUri)) };
    }
    if (id === 'auth.refresh') return rotate(surface, body.refresh_token);
    if (id === 'auth.mfa.verify') return verify(surface, body, bearer);
    if (id === 'auth.register') return register(body);
    if (id === 'auth.verify_email') {
      const user = emails.get(body.token);
      if (!user || user.surface !== surface) return { code: 1102 };
      emails.delete(body.token);
      user.verified = true;
      return { data: {} };
    }
    if (id === 'auth.password.reset') return { data: {} };

    const grant = access.get(bearer);
    if (!grant || grant.session.account.surface !== surface || grant.session.revoked) return { code: 1102 };
    if (now() >= grant.expires) return { code: 1101 };
    const { session } = grant;
    const user = session.account;
    if (user.mandatoryMfa && !session.mfa && !restrictedMethods.has(id)) return { code: 1103 };
    switch (id) {
      case 'auth.user_info': return { data: user.profile };
      case 'auth.menu': return { data: [{ id: 1, name: 'home', path: '/home', component: 'view.home', meta: { title: 'Home' } }] };
      case 'auth.logout':
        session.revoked = true;
        return { data: {} };
      case 'auth.mfa.enroll': return enroll(session);
      case 'auth.mfa.disable':
        if (user.mandatoryMfa) return { code: 1103 };
        if (body.password !== user.password || !acceptsTotp(user.otpUri, body.totp)) return { code: 1100 };
        delete user.otpUri;
        delete user.recovery;
        session.mfa = false;
        return { data: issueAccess(session) };
      case 'auth.password.change':
        if (user.password !== body.old) return { code: 1203 };
        if (typeof body.new !== 'string' || [...body.new].length < minPasswordChars) return { code: 1001 };
        user.password = body.new;
        for (const other of sessions) if (other.account === user && other !== session) other.revoked = true;
        return { data: {} };
      default: return { code: 1002 };
    }
  };
}
