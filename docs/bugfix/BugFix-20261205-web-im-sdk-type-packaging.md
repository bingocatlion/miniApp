# BF-20261205-WEB-142 浏览器 SDK 公开声明与打包

## 现象

公开 TypeScript 的两个入口均缺少群创建、群身份读取、成员操作，以及回复、编辑、撤回和回应四种消息操作。严格编译的回归先报告 `TS2339`、`TS2551` 和缺少 `Wire2MessageTarget` 导出。用生成声明夹具执行 SDK 包装脚本时，目标包仅含 `index.d.ts` 和生成的声明，断言列出七份未复制的声明。干净目录的默认包还出现 `cp: pkg: Not a directory`。

## 修复

- 两套公开声明使用相同的群聊结果和消息目标类型。方法标为可选，调用方在加载运行包后检查对应导出。群身份的生成绑定声明也指定准确结果类型。
- 全量构建将所有公开声明复制到各目标，并为默认包创建目录。SDK CI 使用轻量夹具覆盖真实包装脚本。
- 包装脚本在调用工具链前检查原本需要的发布脚本。缺失脚本的恢复及完整发布流程另见 [WASM 历史与发布检查](BugFix-20261205-web-im-wasm-release-gates.md)。
- Web 静态源码归档加入兼容声明入口，可以在解包后运行同一套严格类型检查。

## 验证

```sh
node --test sdk/scripts/build-wasm-packaging.test.mjs
pnpm --filter @mp/im-web test:preflight
pnpm --filter @mp/im-web test:distribution
```

在独立目录按锁文件离线安装并重建网页，18 个静态文件逐字节一致。验证使用原 WASM，群聊和回复等新版浏览器导出的生成与运行仍待验收。仓库全量 SDK 静态检查另发现两份原生示例与一份群聊存储测试仍显式阻塞异步运行时。 [回执](../../openspec/changes/standalone-web-im/evidence/local-web-sdk-types-packaging.json)
