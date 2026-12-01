# IM 关闭等待中断后继续清理

兼容入口在最后清理安全内存之前已经报告停止。实测用读锁暂停这一步，取消关闭等待后状态变为已停止，下一次关闭会直接返回。

`mp-im::ProtocolLifecycle` 统一管理周期任务，序列化启动和关闭。兼容宿主的事件消费、设备通知、死信重放、保留清理和端点 outbox 随同一周期停止。共享生命周期等待周期任务结算，再执行宿主提供的收尾，全部完成后才释放周期。取消等待时保留原周期，后续关闭可继续等待，重复启动仍被拒绝。

独立网关使用同一生命周期管理频控维护和设备遥测。其关闭回调继续排空 WebSocket 清理和原有后台任务。 [共享生命周期](../../crates/mp-im/src/runtime.rs) [兼容宿主回归](../../crates/mp-server/src/messaging/protocol_server.rs) [独立网关接入](../../crates/mp-im/src/bin/mp-im-gateway.rs)

兼容宿主的 34 项协议服务测试通过。锁住安全内存时首次关闭等待超时，立即重启被拒绝。释放锁后再次关闭，标记的容器被清理，随后可重新启动。独立网关在本机 PostgreSQL 17.12 与 Redis 上通过 3 项进程合同。排空期间就绪和新升级均返回 503，已有 WebSocket 正常回复 Ping，停机前写回一项离线推送结果。数据库权限恢复后网关重新就绪。 [独立进程验收](../../crates/mp-server/tests/im_platform_device_id_postgres_test/standalone_delivery.rs)
