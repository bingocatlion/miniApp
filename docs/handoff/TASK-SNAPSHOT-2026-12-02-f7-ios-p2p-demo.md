# F7 12.2 iOS 宿主 P2P 演示

iOS 演示新增可选 P2P 页。它使用既有签名宿主配置申请规范 App 的启动票据，并通过 `AppSession.p2p()` 取得应用范围内的连接和邮箱。页面显示监听登记、发现设备、已选目标与发送回执。邮箱同步后保留待处理批次，由用户确认删除。密文格式与 Android 演示相同，使用带必要填充的标准 Base64，解码后最大 64 KiB。

两个独立 Swift 宿主使用真实本机 Auth、PostgreSQL 17.12、Redis、NATS 和 Wire2 WSS，验证 1 KiB Iroh 直连数据、发现和离线事件、邮箱回退、收件端重启、同步重放及显式确认。原生 SDK 探针和演示适配器各通过一项，加载固定原生库副本复验后分别耗时 6.23 秒和 4.67 秒。探针通过系统沙箱限制为本机回环通信。负载格式合同验证了上限、往返和无效输入。

SwiftUI 和强类型 SDK 绑定通过 ARM64 iOS 模拟器目标类型检查，默认 IM 与 Dimina 配置的 Release 构建通过。修复 `netdev` 与 `netwatch` 依赖后，使用同批 Swift、Iroh 原生静态库及 `Network.framework` 完成 P2P Release 应用与独立探针链接。两个产物均为 ARM64 iOS Simulator 27.2，应用签名通过校验。同一专用 iOS 27.2 模拟器随后通过两项独立验证。 [回执](../gates/evidence/f7-local-ios-p2p-demo/receipt.json) [构建与复验](../../examples/host-demo/ios/README.md#p2p-发现直连与离线邮箱)

- 发布配置下的原生宿主执行 XCUITest，通过 P2P 标签打开系统文件选择器，取消后回到 P2P 页。1 项通过，耗时 26.597 秒。 [宿主截图](../gates/evidence/f7-local-ios-p2p-demo/p2p-entry.png)
- 两个独立模拟器进程运行 Swift 演示适配器，经真实本机 Auth、PG17、Wire2 WSS 和 Iroh 完成证书握手、1 KiB 直连、离线入库以及重启后的同步重放和显式确认。1 项通过，耗时 8.62 秒。测试切片绑定 `127.0.0.1`，关闭外部发现、中继和端口映射。 [回环补丁](../../examples/host-demo/ios/Tests/Fixtures/iroh-loopback-simulator.patch)

iOS 16、双账号界面收发和两台物理设备待验。
