# 授权策略版本按租户 UUID 识别

旧消费者用事件里的租户字符串建立本机版本记录。同一 UUID 带连字符或使用大写时会得到两条记录。在已接受版本 7 后，旧消费者会把同一租户另一种写法的版本 3 当成新版本。

`mp-im` 现在解析租户 UUID，再用 UUID、应用和账号记录最高版本。重复或较旧版本跳过缓存失效。缓存失效回调接收规范化 UUID，`mp-server` 继续按原路径提供本机缓存。

兼容宿主合同发送同租户两种 UUID 写法的事件。两种写法查询出的版本均为 7。真实 NATS JetStream 合同继续验证两个节点分别接收事件、保留最高版本并隔离其他租户与应用。 [消费回归](../../crates/mp-server/tests/authorization_policy_cluster_invalidation_contract_test.rs)
