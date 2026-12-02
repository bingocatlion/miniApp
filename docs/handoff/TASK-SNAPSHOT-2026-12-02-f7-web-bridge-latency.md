# F7 Web 扩展桥主线程基线

2026-12-02 完成 Web BR-06 样本，实测 Dimina 在 Chrome 主线程调用已安装的 WASM 扩展桥处理器。握手、读取发布元数据和票据拒绝各采 256 次，三条路径的 p99 均为 0.1 ms。Chrome 启动和桥事件目录测试 2/2 通过。SDK 静态 `block_on` 检查为零命中。

同日追加 `MPAuth.onEvent` 建立订阅的 256 个真实 worker 样本。每次核对授权首帧及取消，主线程处理 p99 为 0.2 ms。F7 13.2 继续追踪原生与 Safari。 [基线和复验命令](../../perf/baseline/sdk-bridge-br06.md)
