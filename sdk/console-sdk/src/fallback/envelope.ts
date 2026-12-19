import { isPlainObject } from './mutation.js';

/** Adds the wire pagination to a result object or wraps a legacy array page. */
export function unwrapResponseData(data: unknown, pagination: unknown): unknown {
  if (pagination === undefined) return data;
  if (isPlainObject(data) && Array.isArray(data.items)) return { ...data, pagination };
  return { items: data, pagination };
}
