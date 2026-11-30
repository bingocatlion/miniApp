# Updates 死信多副本领取与恢复

两个 worker 可以先后读到同一条待处理记录。原先的状态更新只按记录 ID 写入。第一个 worker 完成后，第二个 worker 仍能用旧快照开始重放。新增回归复现了第二个 worker 也写入了一条 PTS 记录。

自动重放先按记录 ID、应用、创建时间、状态、尝试次数和到期时间条件领取。内存仓储在同一把锁下更新，PostgreSQL 在同一次条件写入中更新。领取记录带 120 秒期限，期限届满可重新领取。完成、终止和退避写回均核对当前领取标记。旧标记的写回返回未更新。

租约通过现有的 `next_retry_at`、`attempt_count` 和 `status` 持久化。PG17.12 的双连接回归同时领取同一记录，验证只有一方成功。推进到到期时间后，第二个连接接管，旧领取和重复完成均无法修改终态。保证从所有自动重放 worker 使用新版本起生效。

```sh
cargo test --locked -p mp-im --features server --lib dead_letter_replay
cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test updates_postgres_runtime_test \
  postgres_dead_letter_replay_recovers_expired_claim_and_rejects_stale_result -- --exact
```
