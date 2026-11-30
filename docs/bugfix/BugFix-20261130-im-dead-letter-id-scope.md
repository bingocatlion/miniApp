# Updates 死信 ID 跨进程冲突

## 原因

原消费者用 Unix 秒和从 1 开始的进程内序号生成主键。两个消费者在同一秒内生成各自首条死信时，主键相同。PostgreSQL 死信仓储按主键写入或更新，遇到同租户主键冲突时可能覆盖先写入的事件。

## 修复

共享批处理使用 UUID 生成 `dlq:<UUID>`。源事件、重试次数和生成时间照常记录。数据库将主键作为字符串使用，现有死信继续按原 ID 查询和重放。

## 验证

共享 crate 的批处理测试覆盖控制事件顺序、按应用分区的 PTS/QTS 写入、无频道 ID 的拒绝、临时失败重试和已领取事件写入失败。用例断言三条失败分别保留为独立、可解析的 UUID 死信记录。

兼容消费者的死信、重试和事件总线指标合同通过。PostgreSQL 实库验证受限账号读写死信及重放租约。JetStream 双节点验证授权广播、审核 outbox 和更新投递。

```sh
cargo test --locked -p mp-im --features server --lib updates::event_bus::batch::tests
```
