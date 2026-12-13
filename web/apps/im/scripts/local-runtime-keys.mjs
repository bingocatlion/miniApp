import { createCipheriv, createHash, createPrivateKey, createPublicKey, randomBytes, sign } from 'node:crypto';

/** Creates independent local signing, envelope and transport secrets; never suitable for production. */
export function createLocalRuntimeKeys() {
  const wrapKey = randomBytes(32);
  const jwtKey = randomBytes(32);
  const deviceCertKey = randomBytes(32);
  const noisePrivateKey = randomBytes(32);
  const rootPrivateKey = randomBytes(32);
  const noise = privateKey('X25519', noisePrivateKey);
  const root = privateKey('Ed25519', rootPrivateKey);
  const noisePublicKey = Buffer.from(createPublicKey(noise).export({ format: 'jwk' }).x, 'base64url');
  const rootPublicKey = Buffer.from(createPublicKey(root).export({ format: 'jwk' }).x, 'base64url');
  const now = Date.now() * 1000;
  const body = {
    version: 1, issued_at_us: now,
    keys: [{
      key_id: createHash('sha256').update('agentbase.wire2.key_id').update(noisePublicKey).digest('hex').slice(0, 16),
      pubkey: noisePublicKey.toString('hex'), not_before_us: now - 60_000_000,
      not_after_us: now + 86_400_000_000, state: 'active',
    }],
  };
  const signature = sign(null, Buffer.concat([
    Buffer.from('agentbase.wire2.keyset.v1\n'), Buffer.from(JSON.stringify(body)),
  ]), root).toString('hex');
  const nonce = randomBytes(12);
  const cipher = createCipheriv('aes-256-gcm', wrapKey, nonce);
  cipher.setAAD(Buffer.from('web-im-jwt'));
  const encrypted = Buffer.concat([cipher.update(jwtKey), cipher.final()]);
  const wrappedJwt = Buffer.concat([Buffer.from([1]), nonce, encrypted, cipher.getAuthTag()]).toString('base64');
  return { wrapKey, jwtKey, deviceCertKey, noisePrivateKey, rootPrivateKey, noisePublicKey, rootPublicKey,
    wrappedJwt, keyset: { ...body, signature } };
}

/** Imports a raw RFC 8410 private key without hand-encoding a public key. */
function privateKey(curve, seed) {
  const prefix = curve === 'X25519' ? '302e020100300506032b656e04220420' : '302e020100300506032b657004220420';
  return createPrivateKey({ key: Buffer.concat([Buffer.from(prefix, 'hex'), seed]), format: 'der', type: 'pkcs8' });
}
