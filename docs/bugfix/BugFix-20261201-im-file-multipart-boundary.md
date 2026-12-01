# 兼容分片上传处理器迁入 IM 基座

共享 `mp-im::protocol::file_multipart` 提供初始化、上传分片、完成与取消四种 Wire2 处理器。它们沿用原方法 ID 和 30 秒时限，解码后将认证上下文和请求交给 `MultipartUploadHost`。兼容宿主继续通过现有文件服务负责账号映射、存储会话和状态写入。 [共享接入](../../crates/mp-im/src/protocol/file_multipart.rs) [兼容宿主接线](../../crates/mp-server/src/messaging/file_gateway_handlers.rs)

独立契约在未实现桩上失败，接线后通过。测试核对分片规划、已持久化媒体字段、实际分片 ETag、完成路径、取消成功和原存储错误。兼容宿主合同覆盖 V5 初始化、分片、完成和另一个会话的取消，并核对内存仓储记录的完成与失败状态。 [独立契约](../../crates/mp-im/tests/file_multipart_contract.rs) [兼容宿主合同](../../crates/mp-server/tests/file_v5_protocol_rpc_test.rs)

真实 Redis 下共享 IM 和网关 893 项、兼容宿主两个文件 RPC 合同与 304 项消息回归通过。`mp-im/server` 锁定构建、迁移依赖边界和 13 项 OpenSpec 严格校验通过。
