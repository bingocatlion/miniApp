# BF-20261204-WEB-104 WebKit 登录后才按用户选择注册通知 Worker

在 Playwright WebKit 中，启用 Web Push 配置后，当前静态包在进入工作区时失去响应。对照使用同一套 Auth、PostgreSQL、WSS 网关和浏览器。基线包正常进入工作区。发生问题时，新包的设备登录、Wire2 凭据和会话核验均返回 200，WSS 已交换握手数据，超时发生在首次注册通知 Worker 的阶段。

登录后的状态查询只读取当前订阅。首次注册 Service Worker 移到用户点击「开启消息通知」之后，必要时从该次点击请求浏览器权限。已启用的订阅仍会按本地版本、Auth 有效期和现有 Worker 状态恢复。真实 Chrome 关页测试继续使用原生 PushManager 与 FCM。 [复验回执](../../openspec/changes/standalone-web-im/evidence/local-webkit-push-lazy-worker.json)
