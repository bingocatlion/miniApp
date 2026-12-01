# 在线授权复查和 Redis 订阅共用网关停机信号

兼容网关的停机广播原先只停止在线授权复查。Redis 订阅由另一个任务持有，直到宿主销毁句柄才取消。独立网关同样仅销毁句柄，停机调用无法等待两个任务实际退出。使用独立 Redis 回归时，旧版在发出停机广播后两秒内持续返回 1 个 Redis 订阅者，触发 `online revocation listener should disconnect on gateway shutdown: Elapsed(())`。

`mp_im::protocol::websocket::platform_revocation::PlatformRevocations` 用一个任务持有授权复查和可选 Redis 监听。外部广播和 `shutdown().await` 都触发同一个停止信号。监听停止接收 Redis 通知，复查等待当前批次返回，此后不再读取下一批授权。两种网关显式等待任务退出，再回收连接。取消等待时可再次调用 `shutdown` 回收同一任务。 [共享实现](../../crates/mp-im/src/protocol/websocket/platform_revocation.rs) [Redis 接入示例](../../crates/mp-im/tests/platform_revocation_shutdown_contract.rs)

在线授权仍由 PostgreSQL 判定。Redis 唤醒会触发批量复查，已失效连接收到加密的 `SESSION(REVOKED)` 和 WebSocket 1008 关闭帧。

真实 Redis 下共享 IM 与独立网关套件通过 902 项，包含停机广播后订阅者数归零及任务退出。G2 兼容 Wire2 步骤同时检查 P2P 乱序吊销、定时授权复查和 Redis 唤醒撤销。 [G2 作业](../../.github/workflows/im-g2.yml)

本机 PostgreSQL 17.12、Redis 与 Wire2 的四项验收通过。兼容宿主分别通过定时复查和 Redis 唤醒撤销，均发送加密终态再关闭连接。独立 Auth 与两个 WSS 网关完成跨节点在线送达 1 条、换节点补齐 5 条和 P2P 吊销。SIGTERM 排空测试确认已受理的离线推送结果写回 1 条。基础 `mp-im/server` 与无 Redis 的 PostgreSQL、ScyllaDB、NATS 宿主组合通过锁定编译。 [兼容实库合同](../../crates/mp-server/tests/im_platform_online_delivery_postgres_test.rs) [独立进程合同](../../crates/mp-server/tests/im_platform_device_id_postgres_test/standalone_delivery.rs)
