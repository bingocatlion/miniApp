# 将正式网页 Wire2 通话纳入完整矩阵

**BF-20261206-WEB-221 · 2026-12-06**

此前的完整 Docker 矩阵只核对文本、群聊、会话操作和附件所需的生成 SDK 能力。浏览器媒体和原生信令分别有验收，但矩阵没有调度正式网页的 Wire2 通话。

完整矩阵加入正式通话用例，并在启动前同时检查 JavaScript 与 WASM 通话导出。Coturn 在主机回环启动，网关从独立项目的私有文件读取 TURN 凭据。用例覆盖两端视频通话、原设备下线后通过邮箱恢复、同账号另一设备隔离及结束通话后的 RTC 和轨道释放。

配置测试验证调度、双层缺项和私有传递。现有冻结包在预检明确缺少通话导出，完整浏览器 Wire2 场景继续等待新版 WASM。 [本地回执](../../openspec/changes/standalone-web-im/evidence/local-web-browser-wire2-matrix.json)
