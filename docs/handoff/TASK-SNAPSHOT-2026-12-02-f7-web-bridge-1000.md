# F7 Web 桥接双引擎验收

Chrome 和 Playwright WebKit 在本机真实运行 WASM、Dimina worker 和渲染框架。两端均通过启动与拒绝、81 个桥事件、IM 凭据拒绝及流溢出恢复。

普通 WebKit 页面的时钟以 1 ms 量化，首次 BR-06 握手 p99 读数为 1 ms。测试页采用跨源隔离后，两端各预热 32 次，四个操作各采样 1,000 次，p99 最大值分别为 0.160 ms 和 0.100 ms。

F7 仍为 41/67。Safari 应用 WebDriver、Android 与 Harmony 的平台性能验收仍待完成。 [性能基线](../../perf/baseline/sdk-bridge-br06.md) [本机回执](../gates/evidence/f7-local-web-bridge-1000/receipt.json)
