/**
 * SecureStorage Port for HarmonyOS backed by Asset Store Kit (bindings.md §6, f7 task 10.2).
 *
 * Entries are isolated by (ns, key): the asset alias is `mp/<len(ns)>:<ns>/<key>`, so no two pairs
 * share an alias. Reading a missing key returns null (never an error). The SDK reaches this class
 * through the synchronous Port handler, which runs on the ArkTS thread while an SDK blocking-pool
 * thread waits, hence the *Sync Asset APIs (API 12+).
 */
import { asset } from '@kit.AssetStoreKit';
import { util } from '@kit.ArkTS';
import { BusinessError } from '@kit.BasicServicesKit';

/** SDK-local storage error code (mp-sdk-core.md §9). */
const STORAGE_ERROR: number = 9020;

/** Port request bodies (snake_case, see sdk/c-abi-core/src/ports.rs). */
interface StorageRequest {
  ns: string;
  key: string;
  value_b64?: string;
}

class StorageResponse {
  value_b64: string;

  constructor(valueB64: string) {
    this.value_b64 = valueB64;
  }
}

/** Error carrying a numeric SDK code; the NAPI layer passes `code` back to the SDK. */
class PortError extends Error {
  code: number;

  constructor(code: number, message: string) {
    super(message);
    this.code = code;
  }
}

export class HarmonySecureStorage {
  private readonly encoder: util.TextEncoder = new util.TextEncoder();
  private readonly base64: util.Base64Helper = new util.Base64Helper();

  /** Reads a value; null when missing. */
  get(ns: string, key: string): Uint8Array | null {
    const query: asset.AssetMap = new Map();
    query.set(asset.Tag.ALIAS, this.alias(ns, key));
    query.set(asset.Tag.RETURN_TYPE, asset.ReturnType.ALL);
    try {
      const found: Array<asset.AssetMap> = asset.querySync(query);
      if (found.length === 0) {
        return null;
      }
      return found[0].get(asset.Tag.SECRET) as Uint8Array;
    } catch (e) {
      if ((e as BusinessError).code === asset.ErrorCode.NOT_FOUND) {
        return null;
      }
      throw new PortError(STORAGE_ERROR, 'secure storage read failed');
    }
  }

  /** Creates an asset or updates its secret without removing the existing entry. */
  put(ns: string, key: string, value: Uint8Array): void {
    const alias: Uint8Array = this.alias(ns, key);
    const attrs: asset.AssetMap = new Map();
    attrs.set(asset.Tag.ALIAS, alias);
    attrs.set(asset.Tag.SECRET, value);
    attrs.set(asset.Tag.ACCESSIBILITY, asset.Accessibility.DEVICE_FIRST_UNLOCKED);
    attrs.set(asset.Tag.DATA_LABEL_NORMAL_1, this.encoder.encodeInto(ns));
    try {
      asset.addSync(attrs);
      return;
    } catch (e) {
      if ((e as BusinessError).code !== asset.ErrorCode.DUPLICATED) {
        throw new PortError(STORAGE_ERROR, 'secure storage write failed');
      }
    }
    const query: asset.AssetMap = new Map();
    query.set(asset.Tag.ALIAS, alias);
    const changes: asset.AssetMap = new Map();
    changes.set(asset.Tag.SECRET, value);
    try {
      asset.updateSync(query, changes);
    } catch (_e) {
      throw new PortError(STORAGE_ERROR, 'secure storage write failed');
    }
  }

  /** Deletes a value; deleting a missing key is not an error. */
  delete(ns: string, key: string): void {
    const query: asset.AssetMap = new Map();
    query.set(asset.Tag.ALIAS, this.alias(ns, key));
    try {
      asset.removeSync(query);
    } catch (e) {
      if ((e as BusinessError).code !== asset.ErrorCode.NOT_FOUND) {
        throw new PortError(STORAGE_ERROR, 'secure storage delete failed');
      }
    }
  }

  /**
   * Port handler entry for `secure_storage.*`. Returns the response JSON, null for "no value", or
   * undefined when the port is not a storage port (the caller tries other handlers).
   */
  handlePort(port: string, reqJson: string): string | null | undefined {
    if (!port.startsWith('secure_storage.')) {
      return undefined;
    }
    const req: StorageRequest = JSON.parse(reqJson) as StorageRequest;
    switch (port) {
      case 'secure_storage.get': {
        const value: Uint8Array | null = this.get(req.ns, req.key);
        return value === null ? null : JSON.stringify(new StorageResponse(this.base64.encodeToStringSync(value)));
      }
      case 'secure_storage.put':
        this.put(req.ns, req.key, this.base64.decodeSync(req.value_b64 ?? ''));
        return null;
      case 'secure_storage.delete':
        this.delete(req.ns, req.key);
        return null;
      default:
        throw new PortError(1001, 'unknown storage port');
    }
  }

  private alias(ns: string, key: string): Uint8Array {
    return this.encoder.encodeInto(`mp/${ns.length}:${ns}/${key}`);
  }
}
