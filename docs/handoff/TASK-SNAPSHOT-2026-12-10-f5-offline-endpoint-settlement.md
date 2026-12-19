# F5 独立 IM 网关离线端点结算

独立网关处理同一条私聊的多个离线端点时，按当前租约持久记录已结算的设备和端点版本。部分端点失败后，下一次认领重新核对授权、在线状态和未读消息，仅处理尚未结算的当前端点。供应商接受请求与数据库写回之间发生进程故障时，该端点仍可能重复收到通知。 [派发设计](../detailed-design/services/mp-im.md)

本机使用真实 Auth 和 WSS 进程、Docker PostgreSQL 17.12、Redis 7.4.12 及受限 `ab_im_app`。同一离线设备登记 FCM 和 Harmony 合成令牌，数据库夹具拒绝第一次 Harmony 结果写回。修复前，断言 `completed FCM outcome must not be repeated` 观察到 2 次，预期 1 次。修复后，FCM 写回 1 次，Harmony 尝试 2 次，原任务确认移除。 [进程回归](../../crates/mp-server/tests/im_platform_device_id_postgres_test/standalone_delivery.rs)

五项本机进程回归通过，覆盖在线收发与断线补齐、两种端点派发配置的停机排空、替换进程接管 300 条积压，以及部分端点故障后的续跑。迁移 0191 在 PostgreSQL 上执行升级、回滚和再次升级，保留既有任务。迁移锁和新迁移的扩展检查通过。核心旧迁移 0015 的两个非并发索引仍触发既有扩展规则测试失败。 [迁移](../../db/migrations/im/2026-12-10-000191_0191_im_offline_push_endpoint_settlement/up.sql)

`mp-im --features gateway-bin --lib` 通过 919 项。另用隔离 Redis 执行并通过 4 项默认忽略用例，独立 PostgreSQL 死信重放夹具未运行。新增进程回归进入网关镜像工作流和源码包验收。 [镜像工作流](../../.github/workflows/im-gateway-image.yml) [源码包验收](../../scripts/test/im-host-source-bundle-test.sh)

F5 保持 55/59。回归覆盖本机投递和结果写回，三通道实际通知抵达及延迟继续由 8.2 验收。 [OpenSpec 清单](../../openspec/changes/f5-im-p2p-runtime/tasks.md)
