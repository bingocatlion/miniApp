/**
 * Diagnostic logging of the SDK. Fields are structured; secrets never reach a sink: tokens and bodies are not
 * logged, and {@link redactHeaders} masks credential headers before any header map is logged.
 */

/** Structured log fields. */
export type LogFields = Record<string, unknown>;

/** Log sink; the default sink drops everything. */
export interface SdkLogger {
  debug(event: string, fields?: LogFields): void;
  info(event: string, fields?: LogFields): void;
  warn(event: string, fields?: LogFields): void;
}

/** Logger that drops every record. */
export const noopLogger: SdkLogger = {
  debug: () => undefined,
  info: () => undefined,
  warn: () => undefined,
};

/** Headers whose values are secrets. */
const SECRET_HEADERS = new Set(['authorization', 'cookie', 'x-csrf-token']);

/**
 * Returns a copy of `headers` safe to log: secret header values are replaced by `***` (the auth scheme is kept).
 * @param headers header map
 */
export function redactHeaders(headers: Readonly<Record<string, string>>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(headers)) {
    if (!SECRET_HEADERS.has(k.toLowerCase())) out[k] = v;
    else {
      const scheme = /^(\w+)\s+/.exec(v)?.[1];
      out[k] = scheme ? `${scheme} ***` : '***';
    }
  }
  return out;
}
