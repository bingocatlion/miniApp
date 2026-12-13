# 通知点击在聊天页加载期间丢失定位

Worker 聚焦已有页面并发出定位消息。如果应用尚未挂载处理器，浏览器仍接受 `postMessage`，原消息地址随后丢失。

现有页面通过一次性 MessagePort 确认接收 Worker 的有效地址。重复地址也确认，浏览历史只在第一次跳转时更新。1.5 秒内未确认时，Worker 复核本地订阅并尝试在原标签页导航。登录状态与会话授权继续走既有检查。

Worker 夹具先复现未确认时没有跳转，再验证同页导航和订阅失效。Chromium 与 Playwright WebKit 运行真实静态应用、同源 Worker 和受控点击地址，验证确认、非法地址和重复点击。系统通知栏点击待实测。 [回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-click-delivery.json)
