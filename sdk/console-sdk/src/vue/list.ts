import { getCurrentScope, onScopeDispose, ref, shallowRef } from 'vue';
import type { Ref, ShallowRef } from 'vue';
import type { Surface } from '../fallback/descriptor.js';
import type { FlatResult, MpApi } from './request.js';
import { mapSdkError } from '../sdk-error.js';
import type { MpFlatError } from '../sdk-error.js';
import type { ConsoleSdkSource } from './sdk.js';

export interface UseListOptions<S extends Surface> {
  sdk: ConsoleSdkSource<S>;
  immediate?: boolean;
  pollMs?: number;
}

interface ListState<T> {
  data: ShallowRef<T | null>;
  error: ShallowRef<MpFlatError | null>;
  loading: Ref<boolean>;
  refresh(): Promise<FlatResult<T> | undefined>;
  stop(): void;
}

/** Runs a generated read independently of Pinia and cancels it when its Vue scope ends. */
export function useList<S extends Surface, T>(
  query: (api: MpApi<S>['api'], options: { signal: AbortSignal }) => Promise<T>,
  { sdk, immediate = true, pollMs = 0 }: UseListOptions<S>
): ListState<T> {
  const data = shallowRef<T | null>(null);
  const error = shallowRef<MpFlatError | null>(null);
  const loading = ref(false);
  let active: AbortController | undefined;
  let poll: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;

  /** Schedules the next read using the SDK's latest rate-limit observation. */
  function schedule(low = false) {
    if (stopped || active || !(pollMs > 0) || !Number.isFinite(pollMs)) return;
    const interval = pollMs * (low ? 2 : 1);
    const retryAfter = error.value?.state === 'rate-limited' ? error.value.retryAfterMs ?? 0 : 0;
    poll = setTimeout(() => { void refresh(); }, Math.min(Math.max(interval, retryAfter), 2_147_483_647));
  }

  /** Refreshes the view, retaining the previous data on failure. */
  async function refresh(): Promise<FlatResult<T> | undefined> {
    if (stopped) return;
    clearTimeout(poll);
    active?.abort();
    const controller = new AbortController();
    active = controller;
    loading.value = true;
    let client: MpApi<S> | undefined;
    try {
      const ready = await sdk();
      if (controller.signal.aborted) return;
      client = ready;
      const result = await ready.flat(() => query(ready.api, { signal: controller.signal }));
      if (controller.signal.aborted) return;
      error.value = result.error ?? (result.pendingApproval ? mapSdkError(null) : null);
      if (!error.value) data.value = result.data;
      return result;
    } catch (cause) {
      if (controller.signal.aborted) return;
      error.value = mapSdkError(cause);
      return { data: null, error: error.value };
    } finally {
      if (active === controller) {
        active = undefined;
        loading.value = false;
        schedule(client?.sdk.rateLimit().low);
      }
    }
  }

  /** Cancels the active transport and prevents future reads for this view. */
  function stop() {
    stopped = true;
    clearTimeout(poll);
    active?.abort();
    active = undefined;
    loading.value = false;
  }

  if (getCurrentScope()) onScopeDispose(stop);
  if (immediate) void refresh();
  else schedule();
  return { data, error, loading, refresh, stop };
}
