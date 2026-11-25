# F5 消息信封 v2 研发快照

## 2026-11-25 · 9.1 共享协议

zymi-windows 的补充设计来自 `6e3c868` 中的消息信封、服务端与客户端设计。核对了 `a352bf1` 的 `crates/zymi-protocol` 协议，并以 `8c416d5` 为服务端同步存储的后续参考。当前实现位于 miniApp 的 `mp-im-protocol`。平台身份、宿主应用及租户映射继续由 miniApp 管理。接口和示例见 [服务设计](../detailed-design/services/mp-im.md#5a-消息信封-v2-协议)。

- F5 完成 2/58。第 9 节消息信封补充设计完成 1/5。
- RED 中 `API_MESSAGES_SEND` 的描述符值为 `None`，期望 `820001`。GREEN 的两项协议合同通过，含独立 protoc 生成的新旧报文的双向验证。
- 对比修改前的描述符与 zymi-windows `a352bf1`。2,948 个旧消息与 23 个旧枚举保留原定义。追加的 72 个消息类型、9 个枚举类型、3 个方法号及 5 个更新字段与上游一致。
- `cargo check --locked -p mp-server --features im`、示例 `message_envelope` 和 OpenSpec 严格校验通过。临时使用上游 wire2 夹具运行协议库测试，427 例通过。直接运行完整协议包测试仍遇到历史的 `im_protocol` 导入和缺失夹具，后续单独修复测试迁移。
- 当前能力可用于编码和解码。下一阶段接入兼容的同步响应、能力门控和设备同步持久化，再接入明文 DM 收发事务。

## 2026-11-25 · wire2 测试迁移

恢复了上游原始 wire2 夹具。协议测试直接读取 crate 内的测试资源，覆盖现有的认证前白名单、控制帧字段和报文向量。重新运行库测试 427 例和信封合同 2 例，全部通过。全量集成测试与历史示例中的旧 crate 名待迁移。问题及复跑方式见 [BF-20261125-35](../bugfix/BugFix-20261125-wire2-test-fixtures.md)。
