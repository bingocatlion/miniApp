# 附件不可用后释放预览

下载原文件收到文件网关的 `404 ATTACHMENT_NOT_AVAILABLE` 时，查看器仍保留之前的 Blob URL，并显示通用重试提示。浏览器复现了已加载的图片在当前权限被拒绝后继续显示。

- 明确的附件不可用回执关闭该文件的预览，取消待处理操作，释放同一附件的预览和下载 URL，并将焦点恢复到预览入口。暂时的网络或存储失败保留已加载预览和重试入口。
- Chromium 和 Playwright WebKit 验证了再次读取被拒绝和群成员失权两种流程，并确认原 Blob URL 均无法再读取。
- 真实 Auth、WSS、PostgreSQL 和 MinIO 使用同一文件连接验证普通群的四类附件。移除后读取返回 404，私聊和发送者读取继续成功。重入后原有授权区间可读，离群期间附件仍然受限。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-attachment-access.json)
