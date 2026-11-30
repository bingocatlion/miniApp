# IM 网关在 Redis 恢复后重新登记

Redis 在启动时不可达，旧运行时固定使用内存注册表。已接入 Redis 的网关在连接断开后也缺少重连和补登记流程。即使 Redis 恢复，已有业务组件仍持有原注册表。

兼容网关和独立网关都通过同一个 `ClusterRuntime` 保留配置的 Redis 注册表。断开时本机查询可读内存视图，共享在线设备查询返回成员不可用。Redis 连接、读和写操作使用一秒的超时。心跳重新登记本节点，已有节点记录仍通过条件更新刷新。初始分片只在共享哈希为空时一起写入。移除本机注册后，心跳停止登记。

## 验证

真实 Redis 的恢复合同使用独立 TCP 代理模拟两次故障。旧实现启动后在首次恢复步骤报出 `live cluster runtime must join Redis after the endpoint becomes reachable`。合同检查原注册表重新发现共享成员、保留另一节点的分片、恢复丢失的本机登记，以及停止后不再登记。

共享库 680 项通过，包含四项实际 Redis 测试。启动期和运行期重连合同、六进程命名空间合同、独立网关签名密钥启动合同均通过。

用 Redis 8.12.0 和 PostgreSQL 17.12 重验独立 Auth 与两个 WSS 网关。跨节点在线送达一条消息，换网关后补齐五条。设备在线视图、已读回执、重试、端点 outbox 与撤销联动也通过。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server \
  --features im,redis-cache,mq-nats --test cluster_redis_runtime_contract_test
```
