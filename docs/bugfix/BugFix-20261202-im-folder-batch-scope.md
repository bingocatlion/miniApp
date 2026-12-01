# 兼容文件夹修改在整批校验后提交

旧实现解析一项就立即写入。回归中第二项文件夹编号非法，接口返回 400，第一项的文件夹却从 0 改为 2。群和频道选择器也缺少生效应用的访问检查。 [RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/dialogs.rs)

共享模块先解码和校验全部应用范围及文件夹编号。宿主再校验当前应用内的群成员、频道成员或频道创建者。仓储只更新目标快照的文件夹字段，按原活动时间排序。重复选择器以最后一项持久化，兼容回执和 Updates 保持请求顺序。写入提交后才推进 PTS。 [共享模块](../../crates/mp-im/src/routing/dialog_state/folders.rs)

PostgreSQL 用一个租户事务提交整个批次，并将提交结果交回宿主。实库合同通过指标包装后的生产仓储注入写入失败，核对已执行的修改回滚、其他账号的快照保持原值、PTS 不推进。ScyllaDB 使用完整快照键的日志批次，状态仓储在一次状态保存中提交。 [PostgreSQL 合同](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs) [共享存储合同](../../crates/mp-server/tests/common/dialog_repository_contract.rs)
