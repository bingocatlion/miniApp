# BF-20261205-WEB-125 附件读取端口撤回后仍显示原预览

同一附件卡片更新读取端口时，已打开的查看器继续持有旧 Blob URL。正在下载原文件的请求也没有取消，响应迟到后仍可能启动浏览器下载。单测重现了卡片保留时旧请求的 AbortSignal 继续有效。

卡片在读取端口或文件字节元数据变更时关闭查看器、终止读取和释放对象 URL。Chromium 和 Playwright WebKit 使用同一个实际组件验证晚到数据被丢弃、旧 URL 不能再读取，以及恢复读取后通过新 URL 解码。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-reader-scope.json)
