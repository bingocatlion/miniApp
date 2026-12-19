import { common } from '@kit.AbilityKit';
import { util } from '@kit.ArkTS';
import { fileIo, picker } from '@kit.CoreFileKit';
import { cryptoFramework } from '@kit.CryptoArchitectureKit';
import { HarmonySecureStorage, MpSdk, PlatformDeviceSigner, PlatformMpConfig, PlatformWire2Config } from '@mp/sdk';
import { DemoProfile, demoMessageId, ed25519PrivateDer, parseDemoProfile } from './DemoProfile';

const MAX_PROFILE_BYTES: number = 32768;

/** Asks the user for one local profile and reads it via the granted document FD. */
export async function importProfile(context: common.UIAbilityContext): Promise<DemoProfile | undefined> {
  const options = new picker.DocumentSelectOptions();
  options.maxSelectNumber = 1;
  options.fileSuffixFilters = ['JSON profile|.json'];
  const uris = await new picker.DocumentViewPicker(context).select(options);
  if (!uris[0]) return undefined;
  const file = await fileIo.open(uris[0], fileIo.OpenMode.READ_ONLY);
  try {
    const stat = await fileIo.stat(file.fd);
    if (stat.size <= 0 || stat.size > MAX_PROFILE_BYTES) throw new Error('Invalid profile size');
    const bytes = new ArrayBuffer(stat.size);
    if (await fileIo.read(file.fd, bytes) !== stat.size) throw new Error('Could not read the complete profile');
    const decoder = util.TextDecoder.create('utf-8');
    return parseDemoProfile(decoder.decodeToString(new Uint8Array(bytes)));
  } finally {
    await fileIo.close(file);
  }
}

/** Exports the unpadded Base64URL used by native SDK configuration and replies. */
function base64url(bytes: Uint8Array): string {
  return new util.Base64Helper().encodeToStringSync(bytes, util.Type.BASIC_URL_SAFE).replace(/=+$/, '');
}

class ImportedSigner implements PlatformDeviceSigner {
  private readonly privateKey: cryptoFramework.PriKey;

  constructor(privateKey: cryptoFramework.PriKey) {
    this.privateKey = privateKey;
  }

  /** Signs the exact device challenge bytes using the imported development key. */
  async signDevice(messageB64: string): Promise<string> {
    const padding = '='.repeat((4 - messageB64.length % 4) % 4);
    const message = new util.Base64Helper().decodeSync(messageB64 + padding, util.Type.BASIC_URL_SAFE);
    const signer = cryptoFramework.createSign('Ed25519');
    await signer.init(this.privateKey);
    return base64url((await signer.sign({ data: message })).data);
  }
}

/** Creates an IM-enabled host and imports its test signing key into Harmony Crypto Framework. */
export async function openProfile(context: common.UIAbilityContext, profile: DemoProfile): Promise<MpSdk> {
  const der = ed25519PrivateDer(profile.signer_seed);
  const noise = new Uint8Array(profile.noise_key);
  try {
    const generator = cryptoFramework.createAsyKeyGenerator('Ed25519');
    const identity = await generator.convertKey(null, { data: der });
    const publicKey = base64url(new Uint8Array(profile.signer_public_key));
    const wire: PlatformWire2Config = {
      app_ref: profile.wire_app_ref,
      noise_private_key_b64: base64url(noise),
      expected_gateway: profile.wire_endpoint ?? undefined,
    };
    const config: PlatformMpConfig = {
      base_url: profile.origin,
      auth_issuer: profile.auth_issuer ?? undefined,
      host_key: profile.host_key,
      host_secret: profile.host_secret,
      storage_root: `${context.filesDir}/mp-demo-${publicKey}`,
      device_id: profile.device_id ?? `harmony-demo-${publicKey}`,
      device_public_key_b64: publicKey,
      im: wire,
    };
    return MpSdk.createPlatform(config, new ImportedSigner(identity.priKey), new HarmonySecureStorage());
  } finally {
    der.fill(0);
    noise.fill(0);
    profile.signer_seed.fill(0);
    profile.noise_key.fill(0);
  }
}

/** Supplies a stable UUIDv7 for one visible send action. */
export function newDemoMessageId(): string {
  return demoMessageId(Date.now(), util.generateRandomUUID());
}
