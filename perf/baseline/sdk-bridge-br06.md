# SDK 扩展桥 BR-06 主线程基线

2026-12-02 在 macOS 27.2.1（Apple M4 Pro、arm64）、Chrome 158.0.8127.38 和本机 Dimina worker 上测试。WASM 使用 `a5883176` 的 `host,single-threaded` 切片，完整 SHA-256 为 `dbcebe0b59191af73498e4515194d72140e46e86f76b1bb320d3b2d252bbc11c`。

| 小程序触发的操作 | 样本数 | p50（ms） | p95（ms） | p99（ms） |
|---|---:|---:|---:|---:|
| `MPAuth.__hello` 成功 | 256 | 0 | 0.1 | 0.1 |
| `MPUpdate.getLaunchInfo` 成功 | 256 | 0 | 0.1 | 0.1 |
| `MPUpdate.getLaunchInfo` 返回票据不匹配 1302 | 256 | 0 | 0.1 | 0.1 |
| `MPAuth.onEvent` 建立订阅 | 256 | 0.1 | 0.2 | 0.2 |

每项预热 32 次，按 8 批各 32 次采样。计时从浏览器主线程进入已注册的 `extModules` 处理器开始，到处理器返回为止，包含票据检查、参数序列化和启动 WASM 调用的同步耗时。计时窗口止于函数返回，后续异步回调、网络和 worker 消息传送各由原有契约覆盖。Chrome 计时器分辨率约 0.1 ms，表中的 0 表示计时器两个读数落在同一刻度。Safari 和原生平台待采样。

订阅样本从真实 worker 执行 `MPAuth.watch` 和 `wx.extOnBridge`，核对返回的 `sub` 及序号为 1 的授权首帧，再执行 `MPAuth.unwatch`。专用夹具每次用 `wx.extOffBridge` 撤下测量回调，只统计 `MPAuth.onEvent` 的同步注册耗时。公开 JS SDK 仍由 BR-03 验证取消时没有 `extOffBridge` 调用。

复验使用 [Web 宿主桥接契约](../../sdk/platforms/web/browser/launch-contract.mjs) 所需的四个本地制品路径，设置 `MP_TEST_BRIDGE_PERF=1`。

```sh
MP_TEST_BRIDGE_PERF=1 node --test sdk/platforms/web/browser/launch-contract.mjs
node scripts/ci/sdk-static.mjs
```

Chrome 同批两项测试通过，事件目录 81 项，21 项经 Dimina worker，60 项直接经 WASM 宿主。静态扫描 `sdk/bindings-*/src` 中的 `block_on` 核实为零命中。
