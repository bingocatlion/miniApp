# F7 Web BR-06 CI 门禁

专用 IM G2 在准备 Chromium、WASM 和 Dimina 后执行真实 worker 的 BR-06。工作流要求测试通过并产生 `BR-06` 测量结果，随后归档 TAP 日志。Web 宿主与桥接合同夹具的修改均可触发工作流。配置回归先因缺少测量步骤失败，接线后与其余静态检查共 32 项通过。 [工作流](../../.github/workflows/im-g2.yml)

本机从 `7d88d5c0` 构建 WASM，使用工作流相同的三个 feature 和关闭调试信息的 dev 配置。Chrome 与 Playwright WebKit 均在跨源隔离的页面中驱动真实 Dimina worker。每个引擎各验证 81 个桥事件，并在四条路径各采 1,000 次。Chrome 的最高 p99 为 0.150 ms，WebKit 为 0.080 ms。加入 2 ms 同步等待后，Chrome 的握手 p99 为 2.035 ms，按预期触发 1 ms 门禁。SDK 源码检查零命中。 [性能基线](../../perf/baseline/sdk-bridge-br06.md) [实测回执](../gates/evidence/f7-local-web-br06-ci-20261206/receipt.json)

新增工作流步骤尚待远端执行。F7 13.2 仍需 Harmony NEXT 的 ArkTS 线程采样。Safari 应用验收继续由真机矩阵跟踪。本机尝试创建 Safari WebDriver 会话时未能建立连接。 [OpenSpec 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)
