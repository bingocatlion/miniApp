# 独立 Web IM 规范消息转发

规范 `messages.send` 此前只接受正文和媒体。转发引用现在在通过幂等检查后按来源会话、序号、作者及随机标识查询，目标仍走正常的发送资格和内容限制。被禁止转发或对当前账号不可见的来源会被拒绝。

网关持久化经过授权的来源信息，在推送、差量和历史中通过 `MessageAnnotations.forward_origin` 交付。已有明文读取端可以继续处理正文。新的 SDK 将来源投影为 `forwardOrigin`，可省略作者及附件说明。

附件转发记录引用原始已提交对象，依目标消息的成员资格提供下载。迁移 `0151` 保留原上传范围外键，另加转发引用，且回收器检查两类消息引用。

真实 Auth、WSS 和 MinIO 验证了受保护内容拒绝、群成员离群与重入、幂等回执和附件下载。原生 SDK 按 PTS 在线同步转发附件，冻结 Chromium 实时收到正文并在复登后回读附件。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-message-forward.json)
