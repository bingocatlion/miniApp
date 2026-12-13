# BF-20261206-WEB-258 通知点击选择 IM 标签页

同源首页出现在 IM 标签页前面时，旧 Worker 会先选中首页。首页未确认消息地址时，旧 Worker 强制导航该标签页。

通知点击现在优先使用明确的 IM 路径。Worker 复用通用首页或登录入口前等待 IM 页面确认。如果没有页面可复用，Worker 复核原订阅并打开目标消息地址。收到确认时保留原文档和会话授权流程。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-window-scope.json)
