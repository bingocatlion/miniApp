export type Fields = Record<string, unknown>

/** Views a JSON object without accepting arrays, primitives, or null. */
export function record(value: unknown): Fields | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Fields : undefined
}

/** Converts SDK arguments to the wire names of the qualified event. */
export function toWire(event: string, fields: Fields): Fields {
  return mapKeys(fields, key => {
    if (event === 'MPAuth.authorize' && key === 'scope') return 'scopes'
    if (event === 'MPRequest.request') {
      if (key === 'header') return 'headers'
      if (key === 'timeout') return 'timeout_ms'
    }
    return key.replace(/([A-Z])([A-Z][a-z])/g, '$1_$2')
      .replace(/([a-z0-9])([A-Z])/g, '$1_$2')
      .toLowerCase()
  })
}

/** Converts bridge response fields into the API names of the qualified event. */
export function fromWire(event: string, fields: Fields): Fields {
  return mapKeys(fields, key => {
    if (event === 'MPRequest.request' && key === 'headers') return 'header'
    return key.startsWith('_') ? key : key.replace(/_([a-z0-9])/g, (_, letter: string) => letter.toUpperCase())
  })
}

/** Copies only the outer fields, including names that shadow prototype methods. */
function mapKeys(fields: Fields, rename: (key: string) => string): Fields {
  const converted: Fields = {}
  for (const [key, value] of Object.entries(fields)) {
    Object.defineProperty(converted, rename(key), {
      value, enumerable: true, configurable: true, writable: true,
    })
  }
  return converted
}
