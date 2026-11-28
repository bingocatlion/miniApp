# @mp/miniapp-sdk

小程序端 SDK 以 ES2017 为目标，生成 `dist/index.mjs`、`dist/index.cjs` 和类型声明。当前工作区版本提供桥接字段转换和 `MpError`。`wx-compat` 构建入口已预留，安装微信兼容层由 F7 2.7 跟踪。 [API 规范](../../docs/detailed-design/sdk/miniapp-js-api.md)

```sh
pnpm --filter @mp/miniapp-sdk build
pnpm --filter @mp/miniapp-sdk test
pnpm --filter @mp/miniapp-sdk test:quickjs
```

`test:quickjs` 从 `PATH` 读取 `qjs`。本地已有 Dimina 源码时，可在临时目录用其随附的 `third_party/quickjs/upstream` 构建 `qjs`，然后把构建目录加到 `PATH`。

```ts
import { MpError, toWire } from '@mp/miniapp-sdk'

const settings = { showPreviews: true }
const data = toWire('MPStore.set', { key: 'preferences', ttlSecs: 60, value: settings })
// { key: 'preferences', ttl_secs: 60, value: { showPreviews: true } }

function wasCancelled(error: unknown) {
  return error instanceof MpError && error.isCancel
}
```
