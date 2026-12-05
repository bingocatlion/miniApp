# F7 12.3 Android 系统通知点击

Android 宿主演示加入系统通知权限与 FCM 设备登记。活动之间切换时沿用连接，应用整体退到后台后主动断开 Wire2。启动页读取 `type=im` 与 `session_ref`。IM 页重连并等待同步，由 SDK 解析当前账号可见的普通私聊，再读取历史。 [配置和复验命令](../../examples/host-demo/android/README.md#后台通知与私聊恢复)

旧版演示已在线互发两条消息，断线后补收五条消息，随后在通知启用按钮处失败。新版本在 Android API 34 ARM64 模拟器通过实际通知栏点击合同。iOS Swift 模拟器探针充当独立发件账号，真实 Auth、Wire2 和 Docker PostgreSQL 验证进入后台、发送离线消息、点击后自动重连。网关在线账号数依次为 2、1、2，界面显示位置 8–12 的五条离线消息，数据库持久化位置为 1–12。 [机器回执](../gates/evidence/f7-local-android-im-notification-20261206/receipt.json)

Android 两个独立宿主界面的在线收发、断线补齐和退出清理通过回归。共用的 Wire2 测试夹具在 iOS 27.2 上复验通过，系统通知仍能打开对应私聊和读取五条离线消息。

FCM 项目配置和设备 token 生效需要供应商验收环境。本机使用同一启动参数构造系统通知，检测真实点击与会话恢复。F7 保留 47/67，F6 保留 61/73。三端供应商送达及 Harmony 演示继续按 F7 12.3 和 F6 12.2 验收。
