# 兼容文件 RPC 注册进入 IM 基座

`mp-im::protocol::file_gateway` 组装 14 个 Wire2 文件方法。方法名、方法 ID、认证和写操作标记沿用平台契约。平台的原注册入口依然执行目录属主校验。共享 `FileAccessHost` 负责接入文件系统配置、租户内 MD5 查询、签名传输和确认。上传、下载及分片仍由各自的共享处理器承接。 [共享清单](../../crates/mp-im/src/protocol/file_gateway.rs) [平台注册](../../crates/mp-server/src/messaging/file_gateway_handlers.rs)

独立契约先在未实现桩上失败，接线后通过，覆盖剩余八个方法及无数据库回退。回退路径直接返回兼容结果。启用数据库时由处理器解码请求并访问宿主。兼容宿主使用模拟对象存储和现有文件服务，验证 14 个方法的注册属性、V5 直传、分片 URL 刷新、上传确认和 MD5 回读。 [独立契约](../../crates/mp-im/tests/file_access_contract.rs) [兼容入口合同](../../crates/mp-server/tests/file_v5_protocol_rpc_test.rs)

真实 Redis 下共享 IM 和网关通过 894 项。兼容宿主通过 3 项文件合同及 304 项消息回归。基础 `mp-im/server` 锁定构建、迁移依赖边界和 13 项 OpenSpec 严格校验通过。
