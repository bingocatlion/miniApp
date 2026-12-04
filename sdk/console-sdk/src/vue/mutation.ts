import { computed, getCurrentScope, hasInjectionContext, inject, onScopeDispose, ref, shallowRef } from 'vue';
import type { ComputedRef, Ref, ShallowRef } from 'vue';
import { LOCAL_ERROR_CODES, localError } from '../errors.js';
import { PERM } from '../generated/permissions.js';
import { uuidv7 } from '../ids.js';
import type { Surface } from '../fallback/descriptor.js';
import type { FlatResult, MpApi } from './request.js';
import { mapSdkError } from '../sdk-error.js';
import type { MpFlatError } from '../sdk-error.js';
import { consoleAccessKey } from './access-codes.js';
import { findApproval } from './approval.js';
import type { MutationApproval } from './approval.js';
import { useConsoleOnline } from './online.js';
import type { ConsoleSdkSource } from './sdk.js';

export type MutationState =
  | 'idle' | 'submitting' | 'forbidden' | 'success' | 'error' | 'conflict' | 'awaiting_approval' | 'offline'
  | 'executed' | 'rejected' | 'expired';

export interface UseMutationOptions<S extends Surface> {
  sdk: ConsoleSdkSource<S>;
  permission?: string;
  hasAuth?: (permission: string) => boolean;
}

export interface MutationRequestOptions {
  signal: AbortSignal;
  requestId: string;
}

interface MutationJob<T> {
  controller: AbortController;
  promise: Promise<FlatResult<T> | undefined>;
}

interface MutationControl<Input, T> {
  state: Ref<MutationState>;
  data: ShallowRef<T | null>;
  error: ShallowRef<MpFlatError | null>;
  approval: ShallowRef<MutationApproval | null>;
  approvalError: ShallowRef<MpFlatError | null>;
  requestId: Ref<string | undefined>;
  disabled: ComputedRef<boolean>;
  run(input: Input, retryRequestId?: string): Promise<FlatResult<T> | undefined> | undefined;
  stop(): void;
}

/** Runs an authorized SDK mutation with one in-flight submission per control. */
export function useMutation<S extends Surface, Input, T>(
  command: (api: MpApi<S>['api'], input: Input, options: MutationRequestOptions) => Promise<T>,
  { sdk, permission, hasAuth }: UseMutationOptions<S>
): MutationControl<Input, T> {
  const access = hasInjectionContext() ? inject(consoleAccessKey, null) : null;
  const permitted = hasAuth ?? access?.hasAuth;
  const state = ref<MutationState>('idle');
  const data = shallowRef<T | null>(null);
  const error = shallowRef<MpFlatError | null>(null);
  const approval = shallowRef<MutationApproval | null>(null);
  const approvalError = shallowRef<MpFlatError | null>(null);
  const requestId = ref<string>();
  const online = useConsoleOnline();
  const disabled = computed(() => !online.value || state.value === 'submitting' || state.value === 'awaiting_approval');
  let job: MutationJob<T> | undefined;
  let approvalTimer: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;

  /** Checks whether the current account is allowed to read approvals. */
  function canReadApprovals() {
    return permitted?.(PERM.admin.approvals.list) === true;
  }

  /** Schedules a poll separately from the mutation's settled response. */
  function scheduleApproval(client: MpApi<'ops'>, approvalId: string, signal: AbortSignal) {
    if (signal.aborted || !canReadApprovals()) return;
    approvalTimer = setTimeout(() => { void pollApproval(client, approvalId, signal); }, 15_000);
  }

  /** Tracks only this action's approval and stops on any terminal status. */
  async function pollApproval(client: MpApi<'ops'>, approvalId: string, signal: AbortSignal) {
    if (signal.aborted) return;
    try {
      const found = await findApproval(client, approvalId, signal, canReadApprovals);
      if (signal.aborted) return;
      approvalError.value = found.error;
      if (found.approval) {
        approval.value = found.approval;
        const status = found.approval.state;
        if (status === 'executed' || status === 'rejected' || status === 'expired') {
          job = undefined;
          state.value = status;
          return;
        }
      }
    } catch (cause) {
      if (signal.aborted) return;
      approvalError.value = mapSdkError(cause);
    }
    scheduleApproval(client, approvalId, signal);
  }

  /** Preserves the same request id on every retry of this SDK operation. */
  async function submit(input: Input, options: MutationRequestOptions): Promise<FlatResult<T> | undefined> {
    try {
      if (options.signal.aborted) return;
      const client = await sdk();
      if (options.signal.aborted) return;
      const result = await client.flat(() => command(client.api, input, options));
      if (options.signal.aborted) return;
      error.value = result.error;
      data.value = result.data;
      if (result.pendingApproval) {
        const id = result.pendingApproval.approval_id;
        approval.value = { approvalId: id, state: 'pending' };
        state.value = 'awaiting_approval';
        if (client.sdk.surface === 'ops') scheduleApproval(client as unknown as MpApi<'ops'>, id, options.signal);
      } else if (result.error) state.value = result.error.state === 'conflict' ? 'conflict' : 'error';
      else state.value = 'success';
      return result;
    } catch (cause) {
      if (options.signal.aborted) return;
      error.value = mapSdkError(cause);
      state.value = 'error';
      return { data: null, error: error.value };
    } finally {
      if (job?.controller.signal === options.signal && state.value !== 'awaiting_approval') job = undefined;
    }
  }

  /** Sends a new action or joins its pending submission. */
  function run(input: Input, retryRequestId?: string): Promise<FlatResult<T> | undefined> | undefined {
    if (stopped) return;
    if (permission && !permitted?.(permission)) {
      if (!job) state.value = 'forbidden';
      return;
    }
    if (job) return job.promise;
    if (globalThis.navigator?.onLine === false) {
      state.value = 'offline';
      error.value = mapSdkError(localError(LOCAL_ERROR_CODES.NetworkUnreachable), false);
      return;
    }

    const controller = new AbortController();
    const id = retryRequestId || uuidv7();
    const promise = Promise.resolve().then(() => submit(input, { signal: controller.signal, requestId: id }));
    job = { controller, promise };
    requestId.value = id;
    error.value = null;
    data.value = null;
    approval.value = null;
    approvalError.value = null;
    state.value = 'submitting';
    return promise;
  }

  /** Aborts the current SDK work and closes the control. */
  function stop() {
    stopped = true;
    clearTimeout(approvalTimer);
    job?.controller.abort();
    job = undefined;
    if (state.value === 'submitting') state.value = 'idle';
  }

  if (getCurrentScope()) onScopeDispose(stop);
  return { state, data, error, approval, approvalError, requestId, disabled, run, stop };
}
