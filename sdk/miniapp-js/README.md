# @mp/miniapp-sdk

小程序端 SDK 以 ES2017 为目标，生成 `dist/index.mjs`、`dist/index.cjs` 和类型声明。公共入口包括环境发现、认证、资料、Store、IM、文件、媒体、受信请求、P2P 和埋点。各方法由宿主按当前应用能力和平台特性执行。在小程序入口导入 `@mp/miniapp-sdk/wx-compat` 可启用七个可选的 wx 接口映射。 [API 规范](../../docs/detailed-design/sdk/miniapp-js-api.md)

```sh
pnpm --filter @mp/miniapp-sdk build
pnpm --filter @mp/miniapp-sdk test
pnpm --filter @mp/miniapp-sdk test:quickjs
pnpm --filter @mp/miniapp-sdk test:cjs
pnpm --filter @mp/miniapp-sdk test:size
pnpm --filter @mp/miniapp-sdk check:size
```

`test:quickjs` 从 `PATH` 读取 `qjs`。本地已有 Dimina 源码时，可在临时目录用其随附的 `third_party/quickjs/upstream` 构建 `qjs`，然后把构建目录加到 `PATH`。

`check:size` 对生产构建的 ESM 和 CommonJS 分别检查核心 8 KiB、完整包 18 KiB 的 gzip 门禁。完整包包含所有公共模块和可选兼容入口。CI 输出报告到作业摘要，超限时退出码为 1。`test:size` 同时验证两条超限分支和文件子路径的实际打包依赖。

可按模块导入，例如 `import { file } from '@mp/miniapp-sdk/file'`。模块公开路径为 `auth`、`user`、`file`、`media`、`store`、`request`、`im`、`p2p` 和 `track`。这些入口与默认 `mp` 共用同一启动和订阅运行时。

```ts
import mp, { MpError } from '@mp/miniapp-sdk'

async function savePreferences() {
  await mp.ready()
  if (mp.canIUse('store.set')) {
    await mp.store.set('preferences', { showPreviews: true }, { ttlSecs: 60 })
  }
}

function wasCancelled(error: unknown) {
  return error instanceof MpError && error.isCancel
}
```
