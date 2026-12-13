# 网页大附件使用预签名分片

网页原有 SDK 上传入口使用单对象直传。启用分片的方法后，大于 5 MiB 的附件按原会话和消息 UUID 使用网关的已认证文件连接。页面通过受信存储源 PUT 指定字节范围，用 ETag 保存已确认分片。重试复用原文件及上传句柄，进度从已确认字节恢复。取消正在上传的任务会中止请求，移除失败草稿时用已知句柄取消暂存上传。

原生 SDK 的续传合同、网页队列单测和 Chromium 与 Playwright WebKit 的真实存储验收均覆盖第二片中断。浏览器测试由原生 SDK 探针提供已认证文件连接，使用网页的实际 PUT 适配器。两端在替换连接后仅重传未确认分片，授权收件方核对整文件摘要。新 WASM 绑定和网页输入栏到文件连接的整体验收待构建恢复。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-direct-multipart.json)
