# BF-20261206-WEB-256 旧通话注销回执阻塞聊天重连

同设备的新 Wire2 连接完成 Auth 和身份复核后，旧实现等待原通话端点注销才通知界面恢复。没有注销回执时，旧端点句柄也一直处于等待状态。

新连接在确认身份后立即接管聊天和通话订阅。原连接单独清理自己创建的端点。浏览器等待注销最多 5 秒，然后释放原端点句柄。退出时统一清理会话拥有的连接。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-call-retirement-reconnect.json)
