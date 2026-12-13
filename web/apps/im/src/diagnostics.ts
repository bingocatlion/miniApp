type Operation = 'login' | 'reconnect' | 'history' | 'message-submit' | 'delivery-confirmation' | 'attachment-upload' | 'attachment-download';
type Outcome = 'succeeded' | 'challenge' | 'rejected' | 'cancelled' | 'unavailable' | 'failed';

export type ImDiagnostics = <T>(operation: Operation, perform: () => Promise<T>, outcome?: (value: T) => Outcome | undefined) => Promise<T>;

let localScope = 0;

/** Classifies failures without retaining the exception or any request data. */
function failureOutcome(cause: unknown): Outcome {
  if (cause && typeof cause === 'object') {
    if ('name' in cause && cause.name === 'AbortError') return 'cancelled';
    if ('status' in cause && typeof cause.status === 'number') {
      if (cause.status === 401 && 'code' in cause && cause.code === 1104) return 'challenge';
      if (cause.status === 429 || cause.status >= 500) return 'unavailable';
      if (cause.status >= 400) return 'rejected';
    }
    if ('kind' in cause && (cause.kind === 'NotReady' || cause.kind === 'Transport')) return 'unavailable';
  }
  return 'failed';
}

/** Correlates operations within a page using a random scope unrelated to the Auth identity. */
export function createImDiagnostics(): ImDiagnostics {
  const scopeId = globalThis.crypto?.randomUUID?.() ?? `page-${++localScope}`;
  let sequence = 0;
  return async (operation, perform, outcome) => {
    const start = performance.now();
    const requestId = String(++sequence);
    let result: Outcome | undefined;
    try {
      const value = await perform();
      result = outcome ? outcome(value) : 'succeeded';
      return value;
    } catch (cause) {
      result = failureOutcome(cause);
      throw cause;
    } finally {
      if (result) console.debug('im_operation', {
        operation, outcome: result, elapsedMs: Math.round(performance.now() - start), scopeId, requestId,
      });
    }
  };
}
