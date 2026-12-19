# F4 消息总线与缓存本机 Docker 验收

F4 6.2 已通过。启用 `mq-nats` 运行 10 项契约测试，Basu、Core NATS 和 JetStream 全部通过，无忽略或筛除。契约覆盖主题管理、单条及批量顺序、消费组、确认和拒绝、健康检查与 Basu 跨进程隔离。NATS 2.15.3 的 ARM64 Docker 容器已启用 JetStream，发布端口仅绑定回环地址。测试结束后已关闭并移除容器。 [验收回执](../gates/evidence/f4-mq-nats-docker-20261205/receipt.json)

F4 6.3 的重试测试也通过。测试在本机代理上中断真实 NATS 连接，验证三次重试及退避时间、单次最终失败计数、批量发送及重连恢复。发布创建后的搜索 outbox 投影验收继续由 6.4 跟踪。

复验时以 `docker run --rm -p 127.0.0.1::4222 nats:2-alpine -js` 启动隔离容器，通过 `docker port` 查询回环端口，再执行以下命令。

```sh
MP_TEST_NATS_URL="nats://127.0.0.1:<port>" \
  scripts/test/run-cargo-test-strict.sh --label mq-contract -- \
  cargo test --locked --offline -j 2 -p mp-server --features mq-nats \
  --test mq_contract_test --test mq_retry_contract_test
```

## Redis 三拓扑

F4 5.5 的本机 Docker 补测使用 Redis 7.4.12，standalone、sentinel 和三个主节点的 cluster 契约各通过一项，无忽略或筛除。两种发现模式均通过回环地址访问，测试结束后已移除夹具容器。 [验收回执](../gates/evidence/f4-cache-redis-docker-20261205/receipt.json)

```sh
MP_TEST_ENV_REDIS_TOPOLOGY_DOCKER=1 scripts/migrate/test-env.sh run -- \
  cargo test --locked --offline -j 2 -p mp-server --features redis-cache \
  --test cache_contract_test
```
