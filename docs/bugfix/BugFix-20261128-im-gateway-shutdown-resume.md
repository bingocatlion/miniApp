# BF-20261128-38 · WSS worker 关闭时丢失 Wire2 恢复快照

- 复现。平台 SDK 通过真实 Auth 与 WSS 上线，在连接保持认证时调用 `ServerHandle::stop(false)`。Actix `stopped` 回调报 `there is no reactor running`，PG17 查不到该令牌摘要对应的恢复快照。
- 修复。WebSocket 启动时登记生命周期，关闭时把注销和恢复快照移交给协议服务持有的 Tokio 运行时。任务处理完毕后释放生命周期登记。主进程等待 HTTP 停止后最多等待五秒，超时记录告警。
- 回归。强制停止 HTTP worker 后，合同等待协议服务收尾，随后直接查询 PostgreSQL 的精确令牌摘要。普通网络断线合同继续核对令牌兑换、五条差量补齐及宿主就绪事件。
