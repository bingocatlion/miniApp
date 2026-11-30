# 首同步事件与钩子复用

两个 Wire2 网关都在首次同步响应入队后释放持久化任务。接入其他队列的 IM 宿主需要复用该事件的租户校验、钩子执行顺序与欢迎消息幂等键。原实现与平台的 `AsyncJobRunner` 放在同一个模块。

`mp-im/server` 现在提供 `mp_im::device_ready`。消费者传入队列行的租户 UUID 与 JSON。模块仅接受已标为释放且授权范围有效的事件，按注册顺序调用具名钩子，并把首个失败返回给消费者。平台入口继续以原导入路径创建专用租约 worker。旧事件载荷和授权幂等键可直接使用。

## 回归

两个新入口在 RED 阶段均运行到 `not yet implemented`。共享测试校验队列租户优先于载荷租户、拒绝未释放事件、钩子重名约束、失败时停止后续钩子、重试顺序和固定授权的欢迎消息键。

- `mp-im/server` 的 669 项运行测试通过。
- PostgreSQL 17.12 上的异步任务 5 项和消息事务 19 项通过。欢迎钩子重试保持同一幂等键，实时推送与补差返回同一条消息。
- 首轮信封套件的 Redis 用例缺少测试服务。补齐环境后，PostgreSQL 和 Redis 的信封套件 16 项全部通过，覆盖首次同步事务、跨节点投递和恢复。

```sh
cargo test --locked -p mp-im --features server
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server \
  --features im,redis-cache,mq-nats --test async_job_runner_test \
  --test im_send_atomic_postgres_test --test message_envelope_sync_postgres_test \
  -- --test-threads=1
```
