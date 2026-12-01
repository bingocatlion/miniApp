# 兼容搜索按已授权应用和账号绑定索引

旧版兼容搜索将所有输入写入实例内同一个索引，联想词读取整个索引，重建时先清空现有条目。新增回归用合成记录检查构造范围，旧版接收了其他应用的记录，断言预期的 `PermissionDenied` 失败。

宿主用已认证连接的应用和协议账号构造 `SearchScope`，并将它传入 `SecureSearchManager::new`。写入、重建和查询结果复核都校验应用与参与者。搜索参数和重建参数中的账号必须等于绑定账号。每个索引实例的联想词因此限定在该范围内。 [构造与回归](../../crates/mp-server/src/messaging/secure_search.rs)

重建在独立的映射中生成完整索引，成功后一次替换。写入、移除和重建按实例串行，读取方看到已提交的完整映射。共享实现接收消息读取和加密适配器，宿主继续提供原查询和错误。 [共享实现](../../crates/mp-im/src/routing/secure_search.rs) [属性测试](../../crates/mp-server/src/messaging/secure_search_property_tests.rs)

修复后的宿主通过 35 项搜索和存储回归。原 32 项逐项通过，新增 3 项覆盖范围拒绝、联想词保留与混合应用候选过滤。G2 的搜索过滤器执行全部 19 项搜索用例。 [G2 配置](../../.github/workflows/im-g2.yml)
