# F6 IM/P2P 错误回归

修复六项旧版 IM 回归，涉及临时口令参数、E2EE 输入校验、群消息撤回时限与助理应答解析。Rust `Debug` 恢复固定诊断原因，宿主错误适配会保留它。助理应答解析使用固定描述，避免格式化原始回复值。公共错误记录和旧版错误码保持兼容。 [问题记录](../bugfix/BugFix-20261206-im-error-context.md)

此前六项失败已在干净的 `3a3ca54e` 复现。本阶段保留全部旧断言，并补充助理应答的日志脱敏回归。带群组与 P2P 的内核单测 1,131 项通过，7 项沿用既有忽略设置。设备会话和基础服务 56 项、P2P 邮箱与路由等集成 20 项、标准 UniFFI 170 项通过。带 IM 与 IndexedDB 的 WASM 宿主编译通过。 [助理应答回归](../../sdk/core/src/im/group/peer_ops.rs) [公共错误记录回归](../../sdk/core/src/error.rs)

F6 当前完成 58/73。7.2 的存储后端选择、日志配置和剩余宿主端口继续跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
