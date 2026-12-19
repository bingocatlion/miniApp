# BF-20261219-IM-280 SDK IM 代码仍按旧错误枚举编译

## 现象

`group_operations_native` 无法构建，错误集中在 `SdkError::Api`、`SdkError::OperationCancelled`、`SdkError::Network` 等旧枚举用法。该错误模型已经是带 `SdkErrorKind` 和结构化记录的 `SdkError`。

## 根因

IM 生产代码、原生群操作模块、附件上传和群验收示例在错误模型迁移后仍保留旧的构造和模式匹配。默认 Web 发布不立即暴露该问题，因为它复用冻结 WASM，原生群资料验收会在编译阶段失败。

## 修复

统一使用 `SdkError::api_failure`、`SdkError::operation_cancelled` 等构造器，并将模式匹配改为读取 `SdkError { diagnostic: SdkErrorKind::..., .. }`。同步更新附件上传、IM 凭据、群操作、发件箱、会话、同步管理器、群资料测试和原生群验收示例，保留原错误码和诊断文本。

## 验证

- `cargo check --locked -p mp-sdk-core --no-default-features --features p2p,updates --example group_operations_native` 通过。
- `cargo test --locked -p mp-sdk-core --no-default-features --features p2p,updates --lib`，986 项通过，6 项按既有 TODO 忽略。
- 真实 Docker PostgreSQL、Redis、MinIO 和三账号 Auth/WSS 群验收 2/2 通过，包含名册权限、群资料在线确认、断线恢复、幂等、角色拒绝、移除拒绝和跨应用拒绝。
- 未启动 WASM 构建，继续使用冻结生成包。
