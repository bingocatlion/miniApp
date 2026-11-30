# 设备投递确认重试清理

## 复现

兼容网关收到 `messages.msgsAck` 后，按应用、账号、设备和 transport ID 查找 L1 投递序号。游标写入和队列清理使用两个存储接口。游标提交后如果清理失败，重试同一 ACK 会看到相等的游标，旧实现跳过删除。

`repeating_delivery_ack_cleans_rows_left_after_cursor_commit` 构造已提交游标 2 和仍有 3 条记录的队列。初次回归测试在删除计数断言中失败，实际 0，预期 2。

## 修复

`mp-im::updates::write::seq_drain::SeqDrainer` 在正数 ACK 时使用已提交游标清理设备队列，覆盖重复确认和中断后的重试。正常重试清理序号 1、2，保留序号 3。清理成功后再次重试返回 0。游标为零的请求仍可读取进度。

`messages.msgsAck` 和 `messages.receivedQueue` 的处理器迁入 `mp-im::protocol::delivery_ack`。兼容宿主提供存储与应用范围，继续负责方法注册和平台指标。

## 验证

- `mp-im` 基础套件 569 项，独立网关与实际 Redis 共 660 项。
- 兼容链路共 51 项，包含实际 WebSocket 确认、原 ACK 接口、应用范围、PostgreSQL 游标与 transport ID、Redis 队列与 NATS JetStream 投递。依赖专用夹具的六项平台测试显式运行。
- 本地双宿主实测在线互发 2 条，断线补齐 5 条，PTS 增量 5。运行号 `01a22ac5-593a-71ae-8bfb-db587368fdaf`。
