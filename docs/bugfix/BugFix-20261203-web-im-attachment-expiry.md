# 独立网关暂存附件回收

## 现象

附件在过期后无法作为新消息发送，但独立网关缺少后台清理。已上传到 MinIO 的过期文件仍占用空间。实库回归中，目录内有一个过期且未引用的对象，回收返回 0，预期 1。

## 修复

按已配置宿主的租户和 App 定期扫描。回收通过独占行锁和一条新的引用查询排除并发提交的消息，再删除存储对象与目录行。失败时保留目录供重试。新上传的对象 UUID 独立于客户端重试键，过期并回收的回执无法绑定下一次上传。

## 回归

使用 `IM_ATTACHMENT_S3_CONTRACT=1` 运行 `web/apps/im/scripts/group-storage.integration.test.mjs`，对照 PostgreSQL 行和 MinIO 对象列表。覆盖存储删除失败、作用域不匹配、行锁、活动对象、已提交对象和重新上传。

`web/apps/im/scripts/native-attachment-transfer.integration.test.mjs` 使用两个独立 Auth 账号经真实 WSS 上传，提交其中一个文件，并核对后台回收完成后的目录和存储。 [暂存回收回执](../../openspec/changes/standalone-web-im/evidence/local-attachment-expiry-reclaim.json)
