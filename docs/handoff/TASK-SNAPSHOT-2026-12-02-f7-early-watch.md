# F7 订阅回执前的事件处理

完成 JS 壳侧的并发订阅缓冲、关闭及溢出恢复。三个新增回归覆盖 256 条容量互不挤占、关闭后清理，以及第 257 条触发单路重建并保留相邻订阅。全套 Vitest 27 项与实际 Chrome Dimina worker 五项通过。生产构建的完整 ESM 和 CommonJS 分别为 15,859 和 17,521 gzip 字节，均低于 18 KiB。

F7 仍为 44/67。5.6 继续跟踪宿主的会话消息及文件、媒体和 P2P 事件生产者。独立 Web IM 仍处于方案评审阶段。 [协议](../detailed-design/sdk/ext-bridge-protocol.md) [回归记录](../bugfix/BugFix-20261202-f7-early-watch-packets.md) [任务清单](../../openspec/changes/f7-host-integration-harmony/tasks.md)
