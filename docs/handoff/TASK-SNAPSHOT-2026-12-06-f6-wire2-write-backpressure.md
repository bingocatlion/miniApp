# F6 原生 Wire2 写入回压

原生 Wire2 的 WebSocket 写入在帧被接受后返回已写入字节数，由发送循环单独等待刷写。此前，TCP 回压使刷写返回 `Pending` 时，`write_all` 会重新提交同一帧。回环测试把 TCP 发送和接收缓冲区请求值设为 16 KiB，先发送 1 MiB，再发送一条标记记录。旧实现的第二帧断言失败。修复后同一断言连续通过 20 次。 [传输设计](../detailed-design/sdk/mp-sdk-core.md)

原生 SDK 库测试通过 1,136 项，7 项保有原有忽略标记。Wire2 同步测试通过 58 项。SDK 工作流加入原生 WebSocket 的三项测试，覆盖 TCP 回压、WSS 握手及 WebSocket ping。 [SDK 工作流](../../.github/workflows/sdk.yml)

签名 APK 内的 ARM64 库与测量制品一致。库为 16,002,320 字节，931 个导出、UDL 和 Kotlin 绑定均与前次制品一致。Android API 34 模拟器连接进程内网关的两轮测试，各核对双账号在线收发 2 条、断线补齐 5 条、历史 5 条和 PostgreSQL 位置 1–7。配置独立网关的试跑仍由相同测试路径驱动 Android 客户端，独立网关的 Android 双账号链路另待验收。 [验收回执](../gates/evidence/f6-wire2-write-backpressure-20261206/receipt.json)

F6 保持 67/73。任务 12.1 的四端分发依赖、任务 11.1 的体积门禁继续跟踪。 [任务清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
