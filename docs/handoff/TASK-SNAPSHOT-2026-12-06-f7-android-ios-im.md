# F7 12.1 Android 与 iOS 宿主跨端私聊

Android API 34 和 iOS 27.2 的两个独立模拟器运行实际演示界面。两名账号经本机 Auth 换取 Wire2 凭据，分别通过 `AppSession.im()` 打开会话。双向在线互发 2 条。切断 Android 的连接后，iOS 界面送出 5 条，Android 重连后按序补齐并核对历史。隔离 Docker PostgreSQL 记录同一会话的连续位置 1–7。Android 退出清空界面，iOS 关闭后回到配置导入。 [联调回执](../gates/evidence/f7-local-android-ios-im/receipt.json)

Android 运行器增加 `--with-ios-ui`，复用原有仪器界面、XCUITest 和服务端消息合同。iOS 演示准备流程补齐共享 Keychain、文件封装、原生媒体实现及其 Lottie 依赖。 [复验命令](../../examples/host-demo/android/README.md#android-与-ios-跨端界面) [iOS 构建修复](../bugfix/BugFix-20261206-f7-ios-demo-shared-platform-sources.md)

F7 保持 47/67。12.1 已补齐 Android 和 iOS 界面跨端模拟器合同，Harmony NEXT 界面及物理设备矩阵仍需验收。 [OpenSpec 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)
