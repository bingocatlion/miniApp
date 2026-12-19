# Harmony IM 与线程固定的执行器

为 Harmony C ABI 启用 IM 后，既有 `on_host_logout` 在 Tokio 多线程调度入口编译失败。IM 构建的退出还需清理设备推送端点，其异步 Wire2 RPC 保留线程本地状态，编译器拒绝在可迁移的任务中执行。

IM 切片在每个宿主实例中惰性创建线程固定的执行器，Wire2 操作和登出共用该执行器。非 IM 切片使用既有运行时。NAPI 的请求结果和消息仍投递到宿主 JS 线程。

两种切片均在 macOS Node 加载实际 NAPI。IM 切片经真实 Auth、隔离 PG17 和 Wire2 WSS 验证发送、重连补齐、历史及退出后的句柄撤销。 [验收回执](../gates/evidence/f7-local-harmony-wire2-2c714f4d/receipt.json)
