import { expect, it } from 'vitest'
import { fromWire, toWire } from '../src/index.js'

it('maps JS-02 field names and JS-08 aliases without changing embedded application data', () => {
  const value = { fooBar: 1, nestedArray: [{ requestId: 'app-data' }] }
  const headers = { 'X-Request-Id': 'application-header' }
  const scopes = ['openid', 'file.write']

  expect(toWire('MPStore.set', { ttlSecs: 5, key: 'test', value })).toEqual({
    ttl_secs: 5, key: 'test', value,
  })
  expect(toWire('MPStore.set', { value }).value).toBe(value)
  expect(fromWire('MPStore.get', { value, updated_at: 'now' })).toEqual({ value, updatedAt: 'now' })
  expect(toWire('MPAuth.authorize', { scope: scopes, codeChallenge: 'challenge' })).toEqual({
    scopes, code_challenge: 'challenge',
  })
  expect(toWire('MPRequest.request', { header: headers, timeout: 1000, baseURL: '/api', data: value })).toEqual({
    headers, timeout_ms: 1000, base_url: '/api', data: value,
  })
  const response = fromWire('MPRequest.request', { headers, status_code: 200, data: value })
  expect(response).toEqual({ header: headers, statusCode: 200, data: value })
  expect(response.header).toBe(headers)
  expect(response.data).toBe(value)
  expect(toWire('MPAuth.getUserInfo', { scope: scopes })).toEqual({ scope: scopes })
  expect(fromWire('MPFile.download', { from_cache: true, file_id: 'cached' })).toEqual({
    fromCache: true, fileId: 'cached',
  })
  expect(Object.keys(fromWire('MPStore.get', JSON.parse('{"__proto__":{"isAdmin":true}}')))).toEqual(['__proto__'])
})
