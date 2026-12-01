# IM 宿主复用上传与下载 RPC

`mp-im::protocol::file_transfer` 持有兼容方法的请求解码、范围端点检查和回执编码。宿主把已认证账号解析为存储账号，提供上传后的落库元数据和下载的实际字节范围。平台适配器仍调用原文件服务，保留原错误映射、直连 S3 上传策略及 30 秒时限。 [共享实现](../../crates/mp-im/src/protocol/file_transfer.rs) [兼容宿主注册](../../crates/mp-server/src/messaging/file_gateway_handlers.rs)

独立契约分别触发上传与下载的未实现桩，迁入后两例通过。上传用例用不同的请求与落库媒体时长验证回执来源。下载用例检查半指定范围返回 400、默认桶及范围截断，并验证大于 64 位有符号上限的文件大小沿用饱和行为。兼容宿主的 V5 合同使用原注册表和文件服务覆盖上传、完整下载及范围下载。 [独立契约](../../crates/mp-im/tests/file_transfer_contract.rs) [兼容宿主合同](../../crates/mp-server/tests/file_v5_protocol_rpc_test.rs)

真实 Redis 下共享 IM 和网关通过 892 项。兼容宿主消息 RPC 通过 304 项。基础 `mp-im/server` 锁定构建、五种生产依赖边界和 13 项 OpenSpec 严格校验通过。
