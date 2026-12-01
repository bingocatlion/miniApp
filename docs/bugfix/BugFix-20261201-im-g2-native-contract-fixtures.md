# F5 实库验收夹具与协议存储检查

首轮 `im-g2` 的 25 个 IM 迁移目标中，两个设备令牌目标失败。兼容合同中的协议存储检查也出现一处失败。 [首次 CI](https://github.com/bingocatlion/miniApp/actions/runs/46557103026)

- PostgreSQL 与 JetStream 的 outbox 测试通过服务器基准库直接运行。数据库可以写入登记事件，但派发事务切换到 `ab_im_worker` 时缺少角色。两个测试改用共享迁移夹具，各自获得完整迁移、角色、RLS 和独立队列。PG17.12 与真实 JetStream 的确认和双节点重试两项均通过。 [本地入口](../../crates/mp-server/scripts/device-token-endpoint-outbox-postgres-nats-docker-test.sh)
- ScyllaDB Wire2 夹具曾与其他测试共用跨租户 outbox。已有索引积压时，批量租约可取到其他夹具的事件。ScyllaDB 5.4.9 本地复现了账号关系残留断言。新夹具为每次运行创建唯一 keyspace，按版本应用全部 CQL，测试结束后回收。共享队列仍有数百条索引记录时，原 Wire2 合同在独立 keyspace 通过。 [Wire2 合同](../../crates/mp-server/tests/device_token_wire2_scylla_contract_test.rs)
- 慢查询静态合同现在检查 `mp-im` 中的阈值、日志字段和操作名，并验证兼容宿主的重导出。协议迁移合同 23 项通过。 [合同入口](../../crates/mp-server/tests/protocol_message_migration_contract_test.rs)
