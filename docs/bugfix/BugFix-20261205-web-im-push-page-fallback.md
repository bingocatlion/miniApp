# Push API 拒绝后的页面通知

当浏览器允许页面通知但 PushManager 拒绝订阅时，原设置显示通用错误。用户已授予的页面通知能力也因此无法开启。

在 `PushManager.subscribe()` 抛出 `NotAllowedError` 且页面通知仍获许可时，继续使用打开的聊天页接收提醒。界面说明适用范围。偏好沿用账号、应用和设备隔离的本地键，使用独立的页面通知取值，复登不会自动请求推送订阅。关闭页面提醒时只移除该偏好。订阅、网络或服务端的其他错误沿用原有错误和重试入口。 [Push API 订阅合同](https://www.w3.org/TR/push-api/#dom-pushmanager-subscribe)

使用真实 Auth、Wire2 与独立网关发送私聊，并在两个浏览器引擎重放订阅拒绝和页面通知 API。修复前未出现页面提醒提示。复验覆盖无正文页面提醒、相同账号复登、关闭后停止提醒以及零订阅写操作。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-page-fallback.json)
