# P2P 通话状态的并发过期清理

网关在单宿主事务里删除全部过期记录，遇到其他事务锁住的记录时会等待。兼容和独立网关均使用该仓储入口。平台租约 worker 已使用分批清理，但 SQL 由平台单独维护。

`mp-im::p2p::call::postgres::expire_call_state_batch` 现在提供共用查询。网关为每次调用传入授权的租户与宿主，每批最多 1,000 条。查询按更新时间取到期记录，使用 `FOR UPDATE SKIP LOCKED` 跳过正在写入的行。锁释放后，仍处于过期范围的记录可在后续扫描清理。平台 worker 在已校验租约和切换数据库角色的事务中使用同一查询。

## PostgreSQL 回归

旧实现对测试锁触发 `canceling statement due to statement timeout`。回归保留一条行锁，检查网关一次删除 1,000 条可用记录，并核对锁内记录、超出批次的记录、保留期边界和另一租户记录均仍存在。

PostgreSQL 17.12 的实库合同 10 项、通话处理器 22 项和共享库 766 项通过。独立 Auth 和两台新构建的网关通过实际 WSS 收发、断线补齐五条消息及 P2P 吊销回归。

```sh
cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test p2p_mailbox_postgres_test --test p2p_call_handler_test -- --test-threads=1
```
