# F6 iOS 宿主原生账号登录

iOS 宿主在导入原生账号配置后，使用 `MpNativeAccountBinder` 提交启动票据。仅有效票据触发 9011 时显示 SwiftUI 登录表单，认证后使用原票据绑定。用户取消返回 9003，绑定队列会等待撤销取消后才成功的认证。宿主的「退出账号」撤销设备会话并释放 IM 资源。 [宿主配置与复验](../../examples/host-demo/ios/README.md#原生账号登录合同)

Swift 和 Kotlin 的应用 IM 句柄提供 `userId()`，来自已验证的 Wire2 账号。iOS 原生账号配置可以省略 `host_user_token` 和 `im_user_id`。旧映射配置继续通过原入口绑定。 [绑定契约](../detailed-design/sdk/bindings.md#应用-im-会话)

Swift 绑定队列的四项回归通过。iOS ARM64 模拟器的配置回归验证两种账号模式。真实本地 Auth、PG17 与 Wire2 WSS 的双宿主复验确认两个句柄各自的账号，发送和接收两条在线消息，补齐五条离线消息，并确认退出后的旧句柄不能再读取账号或历史。Android 生成接口随 UDL 同步，离线 JVM 测试 57 项通过、1 项沿用跳过。

iOS 27.2 ARM64 模拟器的 XCUITest 使用同一套 SwiftUI 表单与生成的原生库，连接本机真实 Auth、分发、通知 worker、Docker PostgreSQL 17 和 Redis。测试核对 1302 不打开表单，取消返回 9003，注册和两种登录完成后可用原票据绑定，再验证退出后的旧票据失效。密码失败阈值触发 1104，冷却中的发码返回 1005。模拟器对系统的保存密码提示选择「暂不保存」。数据库确认一条原生账号、两枚已消费验证码、六份已撤销设备会话及已解除绑定的设备。

原生账号到 Wire2 的同一条端到端链路、iOS 和 Android 物理设备以及其他语言绑定继续由 F6 4.7 跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
