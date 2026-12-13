# 独立网关分片上传

本地 PostgreSQL 与 MinIO 合同在第一次调用 `file.multipartInit` 时触发 `InvalidConstructorId(564)`。独立网关配置了普通文件 RPC，分片 RPC 尚未装配存储宿主。

共享分片处理器沿用现有方法 ID。独立上传以认证的租户、宿主、上传者和目标会话登记文件预期摘要。分片顺序可重放，重复分片复用原回执。完成时按顺序组装、核对摘要并回读 S3。取消清除暂存字节并终止句柄，过期回收同步清理仍保留的分片。

原生验收使用实际 Auth 和 WSS 在重建文件连接后续传，接收方按范围下载并验算原字节。受限实库合同覆盖跨账号请求、重复上传、冲突分片、缺片、摘要不匹配和取消。 [分片验收回执](../../openspec/changes/standalone-web-im/evidence/local-attachment-multipart.json)
