import { existsSync, readFileSync, realpathSync } from 'node:fs'
import { pathToFileURL } from 'node:url'
import Ajv2020 from 'ajv/dist/2020.js'

const schema = JSON.parse(readFileSync(new URL('catalog.schema.json', import.meta.url), 'utf8'))
const ajv = new Ajv2020({ allErrors: true })
ajv.addSchema(schema, 'bridge-catalog')
const catalogSchema = ajv.getSchema('bridge-catalog')
const failureSchema = ajv.compile({ $ref: 'bridge-catalog#/$defs/failure' })
const CREDENTIAL = /\b(?:mpat|mprt|mpdv|mpac|mpcr|mpmt|mplt|mps|mphu|whsec|hk)_/i
const FRAMEWORK = new Map([
  ['ticket_mismatch', 1302], ['capability_missing', 3004], ['invalid_virtual_path', 1103], ['surface_disabled', 9012],
  ['not_implemented', 9012], ['unknown_event', 9013], ['bridge_too_old', 9014],
  ['payload_too_large', 1001], ['event_overflow', 9015],
])

/** Reads the event names in protocol §6 and adds the handshake and subscription companions. */
function protocolEvents(markdown) {
  const section = markdown.match(/^## 6\. [^\n]+\n([\s\S]+?)(?=^## 7\. )/m)?.[1]
  if (!section) throw new Error('could not find protocol section 6')
  const expected = new Map()
  let events
  for (const line of section.split('\n')) {
    const module = line.match(/^### (MP[A-Za-z0-9]+)\b/)?.[1]
    if (module) {
      events = new Set(['__hello'])
      expected.set(module, events)
    } else if (events && line.startsWith('| `')) {
      const eventColumn = line.split('|')[1]
      for (const [, event] of eventColumn.matchAll(/`([a-z][A-Za-z0-9]*)`/g)) events.add(event)
    }
  }
  for (const events of expected.values()) {
    if (events.has('onEvent')) {
      events.add('watch')
      events.add('unwatch')
    }
  }
  return expected
}

/** Rejects malformed, incomplete, or ambiguous fixture catalogs. */
export function validateCatalog(catalog, protocolMarkdown) {
  if (!catalogSchema(catalog)) throw new Error(ajv.errorsText(catalogSchema.errors))
  const expected = protocolEvents(protocolMarkdown)
  const seenModules = new Set()
  const failures = new Set()
  for (const failure of catalog.failures) {
    validateFailure(failure)
    if (failures.has(failure.name)) throw new Error(`duplicate failure ${failure.name}`)
    failures.add(failure.name)
  }
  for (const module of catalog.modules) {
    if (seenModules.has(module.module)) throw new Error(`duplicate module ${module.module}`)
    seenModules.add(module.module)
    const missing = new Set(expected.get(module.module))
    for (const event of module.events) {
      const name = `${event.module}.${event.event}`
      if (event.module !== module.module || !missing.delete(event.event)) {
        throw new Error(`unexpected or duplicate event ${name}`)
      }
      if (event.fail.some(failure => !failures.has(failure))) throw new Error(`unknown failure for ${name}`)
    }
    if (missing.size) throw new Error(`missing events ${[...missing].map(event => `${module.module}.${event}`).join(', ')}`)
  }
  for (const module of expected.keys()) {
    if (!seenModules.has(module)) throw new Error(`missing module ${module}`)
  }
}

/** Validates a redacted framework failure. */
export function validateFailure(failure) {
  if (!failureSchema(failure)) throw new Error(ajv.errorsText(failureSchema.errors))
  const { result, event } = failure
  if (result.type !== 'error' && result.errCode !== result.code) throw new Error(`mismatched error codes for ${failure.name}`)
  const prefix = `${event}:fail `
  const phrase = result.errMsg.slice(prefix.length)
  if (!result.errMsg.startsWith(prefix) || !/^[A-Za-z][A-Za-z .,:()-]*$/.test(phrase) || CREDENTIAL.test(phrase)) {
    throw new Error(`invalid fail message for ${failure.name}`)
  }
  if (CREDENTIAL.test(JSON.stringify(result.details))) throw new Error(`credential in failure details for ${failure.name}`)
}

/** Loads the checked fixture directory for the CLI and generators. */
export function loadCatalog() {
  const catalog = JSON.parse(readFileSync(new URL('catalog.json', import.meta.url), 'utf8'))
  const protocol = readFileSync(new URL('../../../docs/detailed-design/sdk/ext-bridge-protocol.md', import.meta.url), 'utf8')
  validateCatalog(catalog, protocol)
  for (const [name, code] of FRAMEWORK) {
    if (!catalog.failures.some(fail => fail.name === name && fail.result.code === code)) {
      throw new Error(`missing framework failure ${name}`)
    }
  }
  return catalog
}

/** Expands the shared request envelope and the per-event expected failures. */
export function materializeFixture(catalog, event, ticket) {
  const name = `${event.module}.${event.event}`
  const request = event.request && { ...event.request, __mp: { ...catalog.envelope, ticket } }
  const fail = event.fail.map(id => {
    const { result } = catalog.failures.find(failure => failure.name === id)
    return { ...result, errMsg: `${name}${result.errMsg.slice(result.errMsg.indexOf(':fail '))}` }
  })
  return { request, success: event.success, fail }
}

if (process.argv[1] && existsSync(process.argv[1]) && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  const catalog = loadCatalog()
  const count = catalog.modules.reduce((total, module) => total + module.events.length, 0)
  console.log(`bridge v${catalog.bridge_version}: ${count} events, ${catalog.failures.length} failure fixtures`)
}
