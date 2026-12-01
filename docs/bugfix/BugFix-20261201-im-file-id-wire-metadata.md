# 文件上传回执共用文件 ID 元数据

兼容 `file.upload` 原先通过宿主的文件模型重复解析标识以生成 `FileIdMeta`。共享的 `mp_im::protocol::file_metadata::file_id_meta` 复用 `mp-kernel` 的解码器，从一次成功解析构造回执。宿主在授权和存储成功后调用同一接口。 [共享实现](../../crates/mp-im/src/protocol/file_metadata.rs) [宿主调用](../../crates/mp-server/src/messaging/file_gateway_handlers.rs)

旧 V1 保留原始哈希和 UUID 文本。二进制 V3、V4、V5 保留原哈希和 UUID 格式。V5 的来源 UUID、关联标记和变体哈希保留原有字段存在性，无法识别的媒体角色或变体仍表示为已设置的 `Unspecified`。无法解析的标识省略元数据。

两个新增单测在未实现桩均因缺少回执失败，迁移后均通过。用例比较四种布局的字段，覆盖非法标识、未来枚举值和全零来源 UUID。 [V5 RPC 合同](../../crates/mp-server/tests/file_v5_protocol_rpc_test.rs)

真实 Redis 下共享 IM 和网关通过 890 项。兼容宿主通过实际注册的 V5 上传与下载 RPC 回归及 304 项消息 RPC 回归。基础 `mp-im/server` 锁定构建和五种生产依赖边界通过。
