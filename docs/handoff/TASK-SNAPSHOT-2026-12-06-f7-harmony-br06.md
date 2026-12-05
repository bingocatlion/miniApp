# F7 13.2 Harmony 桥耗时本机基线

实际 Dimina 1.8.0 扩展分发器、Harmony 包装、N-API 及 Rust SDK 在同一本机进程完成三轮测量。测试对握手成功和跨应用票据拒绝分别预热 32 次，各计 1,000 个样本。六组处理器 p99 均小于 1 ms，最高 0.181083 ms。所有完成回调均发生在处理器返回之后，按回执核对 Node 主线程及成功或 1302 拒绝。 [基线](../../perf/baseline/sdk-bridge-br06.md#harmony-本机-n-api)

在临时副本注入 2 ms 同步等待后，授权路径 p99 为 3.136750 ms，BR-06 按预期失败。生产包装保持原有调用方式，测量只包在测试注册器上。绑定源文件的同步等待扫描零命中。 [三轮回执](../gates/evidence/f7-local-harmony-br06/receipt.json)

本机重链已构建的真实 Harmony Rust 静态库，回环分发夹具提供测试票据。F7 保持 47/67，13.2 的 Harmony NEXT ArkTS 线程实测仍待验收。 [任务清单](../../openspec/changes/f7-host-integration-harmony/tasks.md)
