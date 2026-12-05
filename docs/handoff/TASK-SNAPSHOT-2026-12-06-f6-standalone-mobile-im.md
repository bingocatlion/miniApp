# F6 12.1 独立 IM 网关的双端宿主联调

Android API 34 与 iOS 27.2 各启动一个宿主演示界面。两个账号通过 `AppSession.im()` 向单独运行的 Auth 换取 Wire2 凭据，然后连接独立 `mp-im-gateway`。在线双向互发 2 条。切断 Android 的 TLS 连接时，iOS 继续发送 5 条，Android 重连后按序回补并读回历史。两端都通过退出后的界面检查。PostgreSQL 记录同一会话的位置 1–7，独立网关日志记录 9 次 WebSocket 入队。 [验收回执](../gates/evidence/f6-local-standalone-mobile-im/receipt.json)

旧跨端合同固定启动内嵌 Wire2，并由测试进程手动消费消息。新增 `--standalone-gateway` 后，同一批界面断言使用实际 Auth 签发的端点和 Noise 公钥。回环 TLS 转发器保留网关的路径，只切断 Android 的首条连接。独立模式由进程自身完成消息投递，验收读取网关入队日志和数据库流水。分发与设备登记使用本机宿主夹具。 [复验命令](../../examples/host-demo/android/README.md#android-与-ios-跨端界面)

复验使用从同一检出构建的合同、Auth 与网关。旧 `mp-migrate` 制品缺少当前设备会话列，已通过使用合同内置的同版本迁移 runner 恢复。本机两个检出共享 Cargo 构建目录时曾读到另一检出的生成协议，经当前检出重新生成后独立网关构建通过，并核对了验收所用二进制的字节一致性。

F6 保持 61/73，F7 保持 47/67。F6 12.1 仍依赖 F7 四端正式分发接入，Harmony 界面继续由 F7 验收。 [F6 任务清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md) [F7 任务清单](../../openspec/changes/f7-host-integration-harmony/tasks.md)
