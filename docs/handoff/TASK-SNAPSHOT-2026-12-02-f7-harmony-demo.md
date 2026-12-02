# F7 Harmony 演示宿主

私聊控制器负责获取和关闭确切启动票据，管理账号绑定、消息订阅、发件箱状态、历史及重新连接。会话关闭后清空界面快照并拒绝迟到消息。对应实际源码已用严格 TypeScript 和四项本机生命周期用例验证。

两个真实 NAPI 宿主复用本地 Auth、隔离 PG17 和 Wire2 WSS，实际通过控制器在线互发两条，断开后补齐五条，历史序号一致，退出后清除消息和当前票据。 [控制器回执](../gates/evidence/f7-local-harmony-demo-controller-b4819ed0/receipt.json)
