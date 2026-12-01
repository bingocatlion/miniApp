# 兼容网关的 P2P 后台任务随网关启停

兼容网关原先在注册 P2P RPC 时启动通话过期清理和对等端吊销投递。停机时一次取出所有句柄，调用方取消等待或超过五秒后便无法继续回收这些任务。同一网关重启又不会重复注册 RPC，因此两个循环也不会恢复。

宿主保留 PostgreSQL 清理仓储、应用范围读取器和吊销投递适配器，每轮启动通过 `mp_im::BackgroundWorkers` 登记任务。宿主先准备本机及可选的 Redis 投递，再启动 P2P 循环。停机优先处理已排队的信号并等待正在执行的清理批次，随后关闭 Redis。取消等待时，后续停机调用继续等待同一个工作任务。 [宿主装配](../../crates/mp-server/src/messaging/protocol_server/p2p_runtime.rs) [共享运行态](../../crates/mp-im/src/runtime.rs)

共享回归在启动前发送停机信号，验证应用范围读取和清理均为零次。修复前读取计数为一次。宿主回归取消两次等待后释放运行中的任务，并验证网关在两轮启停都清理配置范围内的通话，其他应用记录保留。G2 执行这组生命周期用例，并用 PostgreSQL 乱序提交的两个吊销事件验证生产启停入口和 Wire2 补发。 [共享调用示例](../../crates/mp-im/tests/p2p_cleanup_shutdown_contract.rs) [G2 作业](../../.github/workflows/im-g2.yml)

真实 Redis 下共享 IM 与独立网关 901 项通过，兼容宿主 34 项通过。真实 PostgreSQL 17.12 和 Wire2 下，乱序提交补发与设备证书轮换吊销两项通过。`mp-im/server` 锁定编译、迁移依赖检查、21 项 CI 配置合同和 13 项 OpenSpec 校验通过。 [实库用例](../../crates/mp-server/tests/im_platform_online_delivery_postgres_test.rs)
