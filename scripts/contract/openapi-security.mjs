/** Describes credentials that are transported in a header or query parameter. */
const key = (name, location, description) => ({ type: 'apiKey', in: location, name, description });

export const securitySchemes = {
  ConsoleBearer: { type: 'http', scheme: 'bearer', bearerFormat: 'JWT', description: 'Console access token for the route audience.' },
  OAuthBearer: { type: 'http', scheme: 'bearer', description: 'OAuth access token of the kind and scope required by the method.' },
  OAuthClientBasic: { type: 'http', scheme: 'basic', description: 'OAuth client authentication using client_secret_basic.' },
  DeviceSession: key('Authorization', 'header', 'Bound or anonymous device session, as required by the method. Send Device followed by the session token.'),
  BoundDeviceSession: key('X-Device-Session', 'header', 'Current device session that accompanies a user Bearer token for IM credentials.'),
  ManifestToken: key('mt', 'query', 'Manifest token issued for the host and device.'),
  HostKey: key('X-Host-Key', 'header', 'Host Key identifier.'),
  HostTimestamp: key('X-Host-Ts', 'header', 'Host signature timestamp.'),
  HostSignature: key('X-Host-Sign', 'header', 'Signature over the request using the host signing key.'),
  HostQueryKey: key('host', 'query', 'Host Key identifier for signed distribution GET requests.'),
  HostQueryTimestamp: key('ts', 'query', 'Host signature timestamp.'),
  HostQuerySignature: key('sign', 'query', 'Signature over the distribution GET request.'),
  DeviceTimestamp: key('X-Device-Ts', 'header', 'Timestamp covered by the manifest-token rotation proof.'),
  DeviceSignature: key('X-Device-Sign', 'header', 'Proof signed by the device key registered for manifest-token rotation.'),
  Wire2Key: key('X-Wire2-Device-Key', 'header', 'Hex-encoded Wire2 X25519 public key.'),
  Wire2Proof: key('X-Wire2-Device-Proof', 'header', 'Hex-encoded Ed25519 device proof binding the Wire2 key to the current session.'),
};

export const consoleSecurity = [{ ConsoleBearer: [] }];
const hostHeader = { HostKey: [], HostTimestamp: [], HostSignature: [] };
const hostQuery = { HostQueryKey: [], HostQueryTimestamp: [], HostQuerySignature: [] };
const clientSecurity = [{ OAuthClientBasic: [] }, {}];
const wireProof = { Wire2Key: [], Wire2Proof: [] };
const consoleUnauthenticated = new Set([
  'auth.login', 'auth.register', 'auth.verify_email', 'auth.refresh', 'auth.password.reset',
]);

const oauthSecurity = new Map([
  ['匿名', []],
  ['设备会话', [{ DeviceSession: [] }]],
  ['客户端凭据', clientSecurity],
  ['用户 token', [{ OAuthBearer: [] }]],
  ['Host Key 签名', [hostHeader]],
  ['Host Key 签名 + 设备签名', [hostHeader]], // The device challenge signature is in the request body.
]);

/** Maps the catalog and the documented surface defaults to OpenAPI security requirements. */
export function operationSecurity(method, route) {
  const { id, roles } = method;
  switch (route.surface) {
    case 'dev':
    case 'tenant':
    case 'admin':
      if (consoleUnauthenticated.has(id)) return [];
      if (id === 'auth.mfa.verify') return [...consoleSecurity, {}];
      return undefined; // Inherit the document-level console bearer requirement.
    case 'public':
      return [];
    case 'open':
      return [{ OAuthBearer: [] }];
    case 'dist':
      if (id === 'dist.manifest.get') return [{ ManifestToken: [] }];
      if (id === 'dist.auth.code2session') return []; // AppSecret is in the request body.
      if (id === 'dist.manifest_token.rotate') return [{ ...hostHeader, DeviceTimestamp: [], DeviceSignature: [] }];
      return [route.method === 'GET' ? hostQuery : hostHeader];
    case 'oauth':
      if (id === 'oauth.im.credentials') {
        return [
          { DeviceSession: [], ...wireProof },
          { OAuthBearer: [], BoundDeviceSession: [], ...wireProof },
        ];
      }
      if (roles.length === 1 && oauthSecurity.has(roles[0])) return oauthSecurity.get(roles[0]);
      throw new Error(`unmapped OAuth credential for ${id}`);
    default:
      throw new Error(`unmapped security surface ${route.surface} for ${id}`);
  }
}

/** Explains credentials that cannot be represented by OpenAPI header and query schemes. */
export function bodyCredentialDescription(id) {
  switch (id) {
    case 'oauth.token':
      return 'Confidential clients authenticate with HTTP Basic or supply client_id and client_secret in the form. SDK clients send Authorization: Device and a .sdk client_id in the form.';
    case 'oauth.introspect':
    case 'oauth.revoke':
      return 'Client authentication is required. Send HTTP Basic or the form credentials for the registered method (client_secret_post or an enterprise client assertion).';
    case 'dist.auth.code2session':
      return 'Send the app_id, app_secret and authorization code in the request body.';
    case 'auth.mfa.verify':
      return 'Use the current session Bearer token to confirm enrollment. For login, present the challenge and verification code in the request body.';
    default:
      return undefined;
  }
}
