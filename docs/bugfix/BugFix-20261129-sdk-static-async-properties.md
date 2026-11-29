# BF-20261129-79 · SDK 静态门禁及异步属性用例

## 复现

SDK 工作流执行 `node scripts/ci/sdk-static.mjs`。生产源码通过后，该命令仍在核心和 WASM 绑定的八个属性测试模块报告 29 处同步等待并退出 1。

## 修复

属性测试使用 Tokio 异步宿主执行用例。Proptest 在独立线程生成输入、接收用例结果并缩减反例，沿用测试名、源文件及随机输入数量。有虚拟时钟的退避用例继续使用暂停时钟。SDK 工作流还执行门禁的进程级回归，验证违规样本的状态码和定位信息。

## 验证

静态门禁对全 SDK 零命中。脚本用例验证核心、绑定、测试源码中植入违规调用时以 1 退出，并返回三处文件位置。正常异步样本以 0 退出。纯源码及正反门禁用例可在工作区根目录复跑。

```sh
node --test scripts/ci/static-checks.test.mjs
node scripts/ci/sdk-static.mjs
```

核心属性测试 24 项通过，1 项沿用现有外部 WebSocket/TCP 服务条件。WASM 绑定的原生前端连接属性测试 4 项通过。远端工作流处于 `disabled_manually`，因此测试 PR 的远程执行证据仍待补齐。 [门禁用例](../../scripts/ci/static-checks.test.mjs)
