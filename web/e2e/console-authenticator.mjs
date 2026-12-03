import assert from 'node:assert/strict';
import { createHmac } from 'node:crypto';

/** Calculates the factor from the disposable account's real enrollment URI. */
export async function authenticatorCode(enrollmentUri, afterStep = -1) {
  const params = new URL(enrollmentUri).searchParams;
  const secret = params.get('secret')?.replace(/=+$/, '').toUpperCase();
  assert.ok(secret && /^[A-Z2-7]+$/.test(secret), 'Expected a base32 enrollment key');
  assert.equal(params.get('algorithm') ?? 'SHA1', 'SHA1');
  const period = Number(params.get('period') ?? 30);
  const digits = Number(params.get('digits') ?? 6);
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  const key = [];
  let word = 0;
  let bits = 0;
  for (const character of secret) {
    word = (word << 5) | alphabet.indexOf(character);
    bits += 5;
    if (bits >= 8) {
      bits -= 8;
      key.push((word >> bits) & 255);
    }
  }
  const stepMillis = period * 1000;
  const now = Date.now();
  const nextStep = (Math.floor(now / stepMillis) + 1) * stepMillis;
  const usableTime = Math.max(now, (afterStep + 1) * stepMillis, nextStep - now < 4500 ? nextStep : now);
  if (usableTime > now) await new Promise(resolve => setTimeout(resolve, usableTime - now + 150));
  const step = Math.floor(Date.now() / stepMillis);
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(step));
  const digest = createHmac('sha1', Buffer.from(key)).update(counter).digest();
  const offset = digest.at(-1) & 15;
  const code = String((digest.readUInt32BE(offset) & 0x7fffffff) % (10 ** digits)).padStart(digits, '0');
  return { code, step };
}

/** Completes the actual restricted-session enrollment form without intercepting its responses. */
export async function enroll(page, reply) {
  assert.equal(reply.status(), 200);
  const { code, data } = await reply.json();
  assert.equal(code, 0);
  const otp = await authenticatorCode(data.otpauth_uri);
  await page.locator('input[autocomplete=one-time-code]').fill(otp.code);
  await page.locator('form button[type=submit]').click();
  return { uri: data.otpauth_uri, step: otp.step };
}
