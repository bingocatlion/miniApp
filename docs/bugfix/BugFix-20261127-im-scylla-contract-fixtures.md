# BF-20261127-52 · ScyllaDB 与 NATS 合同夹具

## RED

- Scylla 设备令牌租约合同在其他设备令牌测试之后执行时，第二次领取取到共享队列中的另一条事件。同一个旧测试二进制在空 keyspace 中通过。
- Scylla Updates 的十个真实用例读取随机回环端口时收到 `Address translation failed: No rule for address`。夹具仅为容器私网地址建立规则，测试实例公布的是宿主回环地址。
- 三个双节点测试将 `ScyllaDb` 作为旧状态路径的配置。当 Scylla feature 启用时，同步构造器试图在现有 Tokio 运行时内启动运行时。NATS 管理路由合同也复现了 lag 为 3 时独立采样的流消息数仍为 1。

## 实现

- 设备令牌租约用例使用独立 keyspace，额外核对首次、重新领取和重试属于同一事件。其他端点用例继续验证预置迁移。
- Scylla 测试翻译表接受已公布的回环端口，并保留容器私网及显式配置支持。
- 双节点消费方和差量读取方共用显式注入的内存后端。真实 JetStream 的管理统计合同等待 lag 和消息数量均达到预期，再验证 HTTP 返回值。

## GREEN

真实 PostgreSQL 17.12、ScyllaDB 5.4.9、Redis 7.4.2 和 NATS JetStream 2.10.26 执行 24 个合同目标。设备令牌 Scylla 合同 9 例、Updates Scylla 10 例、双节点 MQ 11 例通过。完整计数 `24/24 passed`，159 例通过，零失败、忽略及跳过。 [G4 本地记录](../gates/G4-f2.md)
