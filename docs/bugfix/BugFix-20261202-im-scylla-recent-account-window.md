# ScyllaDB 兼容消息查询按应用取近期窗口

兼容按 ID 查消息曾用 ScyllaDB 的全局账号列表填充最近候选。账号在多个应用复用时，其他应用的新记录可能挤掉当前应用的旧消息。只在元数据记录 ID 的旧消息也无法由原生索引补齐。

ScyllaDB 实现已有的 `find_recent_by_user_for_app` 仓储接口。发出记录和收到的私聊分别按连接应用和协议账号分页读取。两条流共用有界时间窗口。按创建时间和 UUID 选取最新候选，自发消息只占一个位置。已有双向私聊读取复用同一分页合并逻辑。宿主随后通过 `mp-im` 执行已有会话权限和请求 ID 校验。

## 回归

- 本机窗口测试覆盖异应用记录、自发消息重复和时间排序。红灯触发未实现断言。修复后窗口测试 1 项和同构建的兼容消息 RPC 321 项通过。
- CQL 合同在独立 keyspace 放入两个应用的账号记录，验证时间窗口排除其他应用、保留两个方向及旧元数据 ID。已在本机 ARM64 虚拟机上的 ScyllaDB 5.4.9 执行，ScyllaDB 仓储套件 17 项全部通过。测试通过回环隧道连接，虚拟机默认外网路由已关闭。 [实库回执](../gates/evidence/f5-local-scylla-eca3aa5c/receipt.json)

```sh
SCYLLA_CONTACT_POINTS=127.0.0.1:9042 cargo test --locked -p mp-server \
  --no-default-features --features diesel-backend,im,scylla-backend,mq-nats \
  --test storage_parity_contract_test \
  scylla::scylla_recent_account_window_filters_app_before_limit -- --exact
```

[窗口实现](../../crates/mp-server/src/repository/scylla_impl/message.rs) [实库合同](../../crates/mp-server/tests/storage_parity_contract_test.rs)
