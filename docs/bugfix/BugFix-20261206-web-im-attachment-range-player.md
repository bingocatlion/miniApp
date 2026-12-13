# BF-20261206-WEB-231 浏览器音视频范围播放

附件 SDK 支持范围读取后，原生播放器仍以整文件 Blob 打开。新增复现录到 Blob 地址。把 Worker 限在推送范围 `/im/` 后，从 `/im` 经历史 API 进入会话的页面仍然复现。该文档的初始地址位于推送范围外。

原生播放器现在请求同源的随机预览地址。Worker 根据请求的 `clientId` 找到实际窗口，由窗口使用当前会话的 SDK 读相应区间。逐片检查长度，并在授权失败、关闭或请求取消时回收通道。根注册覆盖常用入口，推送继续使用原有注册。 [Service Workers 请求来源](https://www.w3.org/TR/service-workers/#dom-fetchevent-clientid)

Chromium 与 Playwright WebKit 使用受控 SDK 复验音视频播放、音频跳转、精确的 206 字节响应、越界 416、其他标签页拒绝、关闭取消以及撤权。正式 Auth 和 Wire2 用例已要求生成包的 JavaScript 与 WASM 同时提供范围导出。冻结包已在启动前报告缺项。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-range-player.json)
