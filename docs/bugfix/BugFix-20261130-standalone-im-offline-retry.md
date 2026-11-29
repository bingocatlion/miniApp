# 独立 IM 网关私聊离线重试

## 复现

独立进程首次通知遇到 HTTP 503 后记录待重试的消息 PTS 和端点版本。重启网关后，已有的过期租约停在 `retrying:1`。在另一个网关恢复连接的设备应使任务进入 `terminal:device_online`。

## 修复

默认 Redis 部署启动 PostgreSQL 重试消费者，按租户与宿主配置、规范私聊事件标识筛选到期任务。筛选先于批次限制。消费者领取租约后重新读取消息、未读位置、端点和授权，查询完整的跨节点设备在线视图，并复用首次投递的供应商。

PostgreSQL 以状态和当前尝试次数校验任务结果。兼容及独立网关都使用此校验，旧租约的迟到结果无法覆盖已接管的任务。临时故障按共享指数退避再次排期。独立 consumer 运行参数见 [部署文档](../detailed-design/ops/deployment.md#独立-im-网关)。

## 验证

- RED 在独立 Auth 和双 WSS 网关上收到 `expected terminal:device_online, actual retrying:1`。
- GREEN 使用受限 PostgreSQL 17.12 与真实 Redis 验证恢复第 2 次尝试、跳过在线设备、拒绝旧端点版本，并在批次大小为 1 时保留排在前面的其他宿主和旧格式任务。
- PostgreSQL 合同覆盖旧尝试迟到、当前任务重新排期及成功状态。
- 独立套件 632 项和兼容外推套件 30 项通过。Redis 并发合同使用真实 Redis 单独运行。
