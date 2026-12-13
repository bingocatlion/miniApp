# 独立文件通道支持预签名分片

在启用独立 S3 直传的文件连接调用 `file.presignedMultipartInit`，原处理器返回 `InvalidConstructorId(570)`。开关只注册了单对象签发和确认。

独立网关复用共享分片方法，绑定目标会话、上传者、文件长度和 SHA-256。S3 地址限定同一暂存键及分片编号，并签名每片的字节长度。重复初始化沿用同一上传。完成先在 S3 校验 ETag 并合并，再回读整文件校验摘要，最后确认正式附件。取消和过期均可终止存储端上传。

受限 PostgreSQL 和回环 MinIO 验证上传首片后的续签、拒绝错误长度与 ETag、拒绝别的账号、重复确认、收件跨片范围、取消和目录回收。另复验生产 WSS 网关的代理与单对象直传。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-attachment-direct-multipart.json)
