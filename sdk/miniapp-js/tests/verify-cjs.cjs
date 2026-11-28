const assert = require('node:assert/strict')
const { test } = require('node:test')
const { default: mp, MpError } = require('../dist/index.cjs')

test('the CJS compatibility entry shares the main SDK and its error type', async () => {
  let hellos = 0
  global.wx = {
    getLaunchOptionsSync: () => ({ query: { __mpa: 'fixture-app', __mpt: 'fixture-ticket' } }),
    extBridge({ event, success, fail }) {
      if (event === 'MPAuth.__hello') {
        hellos++
        success({ bridge_version: 1, min_bridge_version: 1, sdk_version: '0.1', modules: ['MPAuth'] })
      } else {
        fail({ code: 9012, errMsg: 'MPAuth.login:fail surface disabled', error_key: 'sdk.surface_disabled' })
      }
    },
  }
  assert.equal((await mp.ready()).available, true)
  assert.equal(require('@mp/miniapp-sdk/file').file, mp.file)
  require('@mp/miniapp-sdk/wx-compat')
  await assert.rejects(wx.login(), error => error instanceof MpError && error.errMsg === 'login:fail surface disabled')
  assert.equal(hellos, 1)
})
