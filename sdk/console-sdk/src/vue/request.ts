import { isPendingApproval } from '../errors.js';
import type { PendingApproval } from '../errors.js';
import type { Surface } from '../fallback/descriptor.js';
import type { ConsoleSdk } from '../instance.js';
import { mapSdkError } from '../sdk-error.js';
import type { MpFlatError } from '../sdk-error.js';

export type FlatResult<T> =
  | { data: T; error: null; pendingApproval?: never }
  | { data: null; error: MpFlatError; pendingApproval?: never }
  | { data: null; error: null; pendingApproval: Pick<PendingApproval, 'approval_id'> };

export interface MpApi<S extends Surface> {
  sdk: ConsoleSdk<S>;
  api: ConsoleSdk<S>['management'];
  flat<T>(call: () => Promise<T>): Promise<FlatResult<T>>;
}

/** Adapts a raw console SDK for Vue hosts without application-specific logout effects. */
export function createVueClient<S extends Surface>(sdk: ConsoleSdk<S>): MpApi<S> {
  return {
    sdk,
    api: sdk.management,
    async flat<T>(call: () => Promise<T>): Promise<FlatResult<T>> {
      try {
        const data = await call();
        return isPendingApproval(data)
          ? { data: null, error: null, pendingApproval: { approval_id: data.approval_id } }
          : { data, error: null };
      } catch (error) {
        return { data: null, error: mapSdkError(error) };
      }
    }
  };
}
