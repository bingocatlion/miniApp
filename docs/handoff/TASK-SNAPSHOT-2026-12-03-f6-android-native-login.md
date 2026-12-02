# F6 Android 宿主原生账号登录

Android SDK 新增 `MpNativeAccountBinder`。它串行执行同一宿主的应用绑定，在有效票据返回 9011 时用 Android `AlertDialog` 收集注册或登录凭据。弹窗随 Activity 的协程取消，认证成功后使用原票据。无效票据返回 1302，用户关闭弹窗返回 9003。若认证在窗口关闭后成功，SDK 撤销新会话后才继续处理绑定队列。 [Android 接口与示例](../detailed-design/sdk/bindings.md#android-受信宿主登录)

宿主 IM 演示在 `im-host.json` 启用 `native_account` 后走该入口，再继续现有的应用 IM 会话。映射账号仍由配置提供 `host_user_token`。 [演示与本地复验](../../examples/host-demo/android/README.md#原生账号登录)

Android JVM 测试 57 项通过、1 项沿用跳过。新增用例覆盖原票据重试、1302 拒绝、用户取消后撤销迟到认证和 Activity 取消时的队列等待。

API 34 ARM64 模拟器安装包含新 SDK 的宿主 APK 和测试 APK。在本机 Docker PostgreSQL 17、Redis、实际 Auth 和分发服务下，仪器测试操作真实 SDK 弹窗。验证无效票据拒绝、取消后重复使用原票据、邮件验证码注册、口令登录、1104 切换验证码、1005 限流与退出。真实通知 worker 投递两封邮件验证码，数据库核对一条原生账号、两枚已消费验证码及六份已撤销设备会话。宿主演示原有的配置入口和内置小程序启动用例也均通过。

仪器用例使用独立账号 SDK 实例和本地 Auth 夹具。宿主 IM 的原生账号登录到 Wire2 收发、iOS 界面和物理设备继续由 F6 4.7 与 F7 验收跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
