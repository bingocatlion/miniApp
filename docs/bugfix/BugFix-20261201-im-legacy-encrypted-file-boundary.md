# 旧加密附件引用迁入 IM 基座

`messages.uploadEncryptedFile` 的参数校验、旧数值 ID 映射和回执编码原先由 `mp-server` 提供。现在宿主注册 `mp-im` 处理器，沿用原方法 ID、认证要求和 10 秒时限。兼容消息的旧数字 ID 回退共用同一个映射函数。 [共享实现](../../crates/mp-im/src/protocol/encrypted_file.rs) [宿主注册](../../crates/mp-server/src/messaging/message_ops_handlers/registration.rs)

共享处理器对已上传、大文件已上传和现有文件选择器分别保留原密钥指纹规则。用宿主原代码记录了同一文件引用在两个会话中的访问哈希。新增回归校验这些旧数值和回执字段，另用未实现桩实际验证空文件引用用例能够触发失败。 [回归用例](../../crates/mp-im/src/protocol/encrypted_file.rs)

真实 Redis 下共享 IM 和网关通过 888 项，兼容宿主消息 RPC 通过 304 项。基础 `mp-im/server` 锁定检查、迁移依赖边界和 13 项 OpenSpec 严格校验通过。
