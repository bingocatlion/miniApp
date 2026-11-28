import { expect, it, vi } from 'vitest'
import { promisify } from '../src/compat.js'
import { MpError } from '../src/errors.js'

it('settles the same JS-01 result or redacted error in Promise and callback modes', async () => {
  const failure = {
    code: 9003,
    errCode: 9003,
    errMsg: 'MPAuth.authorize:fail cancel',
    error_key: 'sdk.cancelled',
    request_id: '0193fc00-0000-7000-8000-000000000001',
    retryable: false,
    details: { reason: 'user_cancelled' },
  }
  const success = { scopes: ['openid'] }
  const succeed = vi.fn(() => Promise.resolve(success))
  const reject = vi.fn(() => { throw failure })

  await expect(promisify(succeed)).resolves.toBe(success)
  await expect(promisify(reject)).rejects.toBeInstanceOf(MpError)
  const called: unknown[] = []
  await new Promise<void>(resolve => {
    expect(promisify(succeed, {
      success(value) { called.push('success', value) },
      fail(error) { called.push('fail', error) },
      complete(value) { called.push('complete', value); resolve() },
    })).toBeUndefined()
  })
  expect(called).toEqual(['success', success, 'complete', success])

  let received: unknown
  await new Promise<void>(resolve => {
    expect(promisify(reject, {
      fail(error) { received = error },
      complete(error) { called.push('error', error); resolve() },
    })).toBeUndefined()
  })
  expect(received).toMatchObject({
    name: 'MpError', code: 9003, errCode: 9003, errMsg: failure.errMsg,
    errorKey: failure.error_key, requestId: failure.request_id, retryable: false,
    isCancel: true, details: failure.details,
  })
  expect(called[5]).toBe(received)
  await new Promise<void>(resolve => {
    expect(promisify(() => Promise.reject(failure), { complete: () => resolve() })).toBeUndefined()
  })
  expect(succeed).toHaveBeenCalledTimes(2)
  expect(reject).toHaveBeenCalledTimes(2)
})

it('keeps complete delivery and observes rejected application callbacks', async () => {
  const error = new Error('callback rejected')
  const report = vi.spyOn(console, 'error').mockImplementation(() => {})
  try {
    await new Promise<void>(resolve => {
      promisify(() => 1, {
        async success() { throw error },
        complete(value) { expect(value).toBe(1); resolve() },
      })
    })
    await Promise.resolve()
    expect(report).toHaveBeenCalledExactlyOnceWith(error)
  } finally {
    report.mockRestore()
  }
})
