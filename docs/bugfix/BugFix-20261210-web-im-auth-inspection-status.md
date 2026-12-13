# BF-20261210-WEB-270 会话复核收到 401 后直接确认撤销

同源 Auth 会话复核已收到明确的 HTTP 401，但错误正文迟迟未完成。旧适配器先读正文，导致明确的撤销一直等待，直到超时后又按临时网络错误处理。单测在 401 头返回后仍未收到预期的失效结果。

适配器直接将该复核接口的 401 交给既有撤销流程，并取消未完成的正文读取。页面停止消息同步，关闭设备面板及聊天工作区。其他 HTTP 状态及成功正文仍按相应的验证和请求时限处理。

Chromium 和 Playwright WebKit 从已打开的聊天进入设备核验，通过实际 HTTP 401 和未完成的正文复现，验证聊天关闭及正文连接释放。测试 Auth 和 SDK 由受控夹具提供。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-auth-inspection-status.json)
