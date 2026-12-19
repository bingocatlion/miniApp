# F7 13.2 Web 扩展流挂载

WebKit 27.2 的 `MPAuth.onEvent` 同步注册 p99 在一次本机复测中达到 1.140 ms，超过 BR-06 的 1 ms 门限。重跑得到 0.580 ms。单元负对照确认 Web 宿主在 Dimina 扩展处理器返回前已经调用了 WASM 注册。

Web 扩展处理器先核对实际容器与启动票据，立即返回取消函数，再经微任务按该 App 和票据注册 WASM 流。挂载前关闭时跳过注册，挂载后关闭时取消并释放句柄。两个使用同一 App ID 的容器仍使用各自的票据。同步处理器计时止于取消函数返回，端到端合同继续核对授权首帧、流内错误和关闭。 [设计](../../openspec/changes/f7-host-integration-harmony/design.md)

16 项 Web 宿主单元测试、TypeScript 检查和构建通过。从本次基线重建无 IM 和启用 IM 的 WASM 后，Chrome 和 WebKit 各通过 8 项合同，均包含 81 个桥目录入口、IM 凭据拒绝和订阅溢出恢复。两引擎对每条路径采样 1,000 次，订阅同步处理器 p99 分别为 0.010 ms 和 0.020 ms。 [性能基线](../../perf/baseline/sdk-bridge-br06.md) [结构化回执](../gates/evidence/f7-web-deferred-stream-20261206/receipt.json)

绑定源码的 `block_on` 扫描零命中。本机 Harmony N-API 重新通过握手与跨应用拒绝的两个 1,000 次采样门禁。F7 保持 49/67，Safari 应用和 Harmony NEXT ArkTS 线程仍需实际验收。 [任务清单](../../openspec/changes/f7-host-integration-harmony/tasks.md)
