# F7 12.3 Harmony 后台通知进入私聊

Harmony 宿主演示新增系统通知授权与 Push Kit token 登记。应用整体退到后台时暂停 Wire2，单实例 Ability 从通知点击收到普通私聊引用。页面恢复连接，等待 IM 同步，再解析私聊对端并读取历史。若系统已经重建进程，当前通知引用等待测试账号配置重新导入后处理。 [操作与验收命令](../../examples/host-demo/harmony/README.md#后台通知与私聊恢复)

旧控制器的通知打开用例在入口断言处失败。17 项演示测试通过。两个独立 macOS Node N-API 宿主经本机 Auth、Wire2 和隔离 Docker PostgreSQL 完成验证。接收方模拟后台断开后，网关在线账号从 2 降到 1，发送方提交五条离线消息。把包含真实私聊引用的点击参数交给演示控制器后，网关恢复两个在线账号，页面状态获得位置 8–12 的五条消息。数据库持久化位置为 1–12。 [本机回执](../gates/evidence/f7-local-harmony-im-notification-20261206/receipt.json)

使用 OpenHarmony Native SDK 5.0.1 交叉链接 ARM64 与 x86_64 原生库，核对两份 ELF 的 N-API 模块入口并装配四模块 DevEco 工程。现场仅有原生 SDK 和 HDC，设备列表为空。签名 HAP、系统通知栏与 Push Kit 实际送达仍需 Harmony 设备验收。F7 保持 47/67，F6 保持 61/73。
