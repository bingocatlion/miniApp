# BF-20261202-20 回退目录测试与 Wire2 退役表

- 宿主回退清单测试比较实际注册的方法与描述符中标为 `Unsupported` 的方法。提交 `4f5c04f8` 已移除 `messages.reorderPinnedForumTopics` 的注册，清单仍保留该 wire ID 和 `retired_wire2` 归属，供旧协议识别。
- 迁移回退目录时，完整性测试预期 201 条，实际注册 200 条。两组编号只差这一条退役方法。迁移前后的目录包含相同的方法号和 501 标签。
- 测试使用 `mp_im::protocol::RETIRED_UPSTREAM_METHODS` 排除退役 wire ID，继续核对其余回退集合完全一致，并逐条执行以验证 501 响应。生产退役策略沿用共享表。

[回归测试](../../crates/mp-server/src/messaging/misc_stub_handlers.rs)
