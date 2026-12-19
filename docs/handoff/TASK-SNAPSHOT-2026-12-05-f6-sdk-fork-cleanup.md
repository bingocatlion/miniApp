# F6 1.2 SDK 分叉清理验收

`mp-sdk-core` 源码与 Cargo metadata 均已核对，SDK crate 的 `bin/`、`src/bin/`、上游 harness 示例和 `sdk-difference-harness` feature 已移除。保留的 G3、G4 和同步示例仍由现有构建使用。

逐模块迁移表规定 `integrated_sdk`、`sdk_api`、`file_protocol_client` 和 `storage_legacy` 随 `im` 编译。宿主绑定仍调用 IM 会话、对话、文件 RPC 或旧本地库接口。分叉设计和 OpenSpec 验收条目已按这项迁移决定对齐。 [迁移表](../detailed-design/migration/sdk-fork-plan.md) [SDK 设计](../detailed-design/sdk/mp-sdk-core.md)

同一工作树分别通过 `cargo check -p mp-sdk-core --no-default-features`、`cargo check -p mp-sdk-core` 和 `cargo check -p mp-sdk-core --features im`。`file,updates` 构建依赖图排除 `mp-im-protocol`，启用 `im` 的反向核对找到该依赖。OpenSpec 验收后 F6 为 55/73。 [F6 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
