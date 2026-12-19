/**
 * dimina ext-module registration for HarmonyOS (bindings.md §6, f7 task 10.3).
 *
 * Call registerMpExtModules(app, sdk) after creating the DMPApp and before launch. Each closure
 * reads its DMPApp's current appConfig.appId on dispatch, so Rust cross-checks it against
 * __mp.appId and the ticket's appId (R28, BD-03). `onEvent` subscriptions bind to the ticket of
 * this container (the supplied launch ticket when present); Dimina calls the returned function on extOffBridge or on
 * mini program destruction.
 *
 * Conversions use only DMPMap get / set and standard JSON. dimina 1.8.0's DMPMap has no keys();
 * its key set is read through toMap().keys().
 */
import { DMPApp, DMPMap } from '@didi-dimina/dimina';
// Not re-exported by dimina 1.8.0 Index.ets; imported from the module path.
import { DMPExtCallback } from '@didi-dimina/dimina/src/main/ets/Bridges/DMPExtModuleHandler';
import { MpBridgeError, MpSdk } from './MpSdk';

/** JSON text → DMPMap (top-level keys set one by one; nested values stay plain JSON values). */
export function toDMPMap(json: string): DMPMap {
  const map: DMPMap = new DMPMap();
  const parsed: Record<string, Object> = JSON.parse(json) as Record<string, Object>;
  for (const key of Object.keys(parsed)) {
    map.set(key, parsed[key]);
  }
  return map;
}

/** DMPMap → JSON text (keys read back one by one, then JSON.stringify). */
export function toJsonString(map: DMPMap): string {
  const out: Record<string, Object> = {};
  for (const key of map.toMap<string, Object>().keys()) {
    out[key] = map.get(key) as Object;
  }
  return JSON.stringify(out);
}

/** Bridge fail body when the SDK error has none (should not happen; defensive). */
function failMap(e: Object, module: string, event: string): DMPMap {
  if (e instanceof MpBridgeError) {
    return toDMPMap(e.failJson);
  }
  return toDMPMap(JSON.stringify({ errCode: 1000, code: 1000, errMsg: `${event}:fail internal error`,
    error_key: 'error.general', module: module } as Record<string, Object>));
}

/** Registers every compiled MP* module on this DMPApp. */
export function registerMpExtModules(app: DMPApp, sdk: MpSdk, launchTicket?: string): void {
  for (const m of sdk.readiness().modules) {
    app.registerExtModule(m, (event: string, data: DMPMap, cb: DMPExtCallback): (() => void) | null => {
      const appId: string = app.appConfig.appId;
      if (event === 'onEvent') {
        let id: number = 0;
        try {
          const ticket = launchTicket ?? sdk.ticketOf(appId);
          if (launchTicket !== undefined && sdk.verifyLaunchTicket(ticket, appId) !== 0) return null;
          id = sdk.bridgeSubscribe(m, ticket, (j: string) => cb.onSuccess(toDMPMap(j)));
        } catch (e) {
          // No live ticket for this container: the subscription stays inert (watch already failed).
          return null;
        }
        return () => sdk.unsubscribe(id);
      }
      sdk.bridgeInvoke(m, event, toJsonString(data), appId)
        .then((j: string) => cb.onSuccess(toDMPMap(j)))
        .catch((e: Object) => cb.onFail(failMap(e, m, event)));
      return null;
    });
  }
}
