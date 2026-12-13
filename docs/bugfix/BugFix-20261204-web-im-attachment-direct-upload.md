# 独立网关单对象预签名直传

本地 PostgreSQL 和 MinIO 合同在调用独立网关的 `file.presignedUpload` 时出现 `InvalidConstructorId(568)`。文件专用连接只有小文件代理和普通分片方法，无法签发独立附件的临时上传授权。

显式启用直传后，网关沿用共享预签名与确认处理器。签名 PUT 绑定临时对象路径、长度、摘要和禁止覆盖条件。通过上传者及会话范围登记预期文件，读取暂存对象后检查字节，再写入独立的正式对象路径并确认。失效的授权不能覆盖正式对象。过期任务清理暂存对象，消息外键仍保护正式对象。

受限实库和 MinIO 合同覆盖签名头遗漏、正文篡改、对象路径替换、过期、重复 PUT、其他账号确认、ETag 不匹配和确认重试。Chromium 实测跨域 PUT，原生 Wire2 验收核对授权、确认、消息提交和收件方下载。 [直传验收回执](../../openspec/changes/standalone-web-im/evidence/local-attachment-direct-upload.json)
