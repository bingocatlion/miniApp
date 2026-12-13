# BF-20261210-WEB-271 公开连接配置超时与重试

浏览器完成账号登录后，公开 IM 配置响应发出头部但正文停住。原实现没有读取时限，页面持续显示连接中。配置的 Auth 宿主前缀发生变化时，配置还会从默认路径读取。

公开配置与会话复核共用现有同源 Auth 适配器。读取整个配置响应的时限为 10 秒。读取失败时，页面保留已认证的设备会话并允许重试连接。重新取得配置和确认设备授权后才显示聊天。

Chromium 与 Playwright WebKit 使用实际未完成的 HTTP 正文复现中断，用受控 Auth 和 SDK 核对超时期间不创建 SDK 连接、只提交一次登录，重试后读到原会话。自定义前缀由单测核对。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-public-config-retry.json)
