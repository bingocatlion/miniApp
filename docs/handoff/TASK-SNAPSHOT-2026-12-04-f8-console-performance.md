# F8 11.6 控制台性能基线验收

三面发布构建各完成三次冷启动。登录首屏 FCP 中位数为 92–112 ms，首次 WASM 加载到实例创建的中位数为 20.4–26.6 ms。三面分别记录 JS、CSS、WASM 和完整发布目录的体积。基线适用于本机 Chrome 和回环网络。 [性能基线](../detailed-design/frontend/performance-baseline.md) · [9 次原始采样](F8-11.6-console-performance.json)

性能脚本 3/3 通过。首次探针等待流式实例化时，三个面均报告缺少测量值。控制台 SDK 使用 `WebAssembly.compile` 和 bindgen 的同步初始化，探针改为记录实际管理模块实例的构造。共用编译和登录夹具后，无障碍回归 3/3 通过，12 次扫描仍为零 serious / critical。 [性能脚本](../../web/e2e/console-performance.mjs) · [无障碍脚本](../../web/e2e/console-live-accessibility.mjs)

F8 进度为 **44/56**。11.4 仍跟踪真实业务矩阵，11.7 跟踪 G4 整体复核。 [任务清单](../../openspec/changes/f8-console-foundation/tasks.md)
