# F7 12.2 iOS P2P 双界面收发

iOS 27.2 模拟器上安装了两个独立的演示应用，各自用真实签名设备和短期宿主授权绑定。XCUITest 轮流操作两个界面，完成监听、互相发现、连接和双向发送。两条 1 KiB 密文不同，接收界面逐字节核对密文、认证发送端点和 trace ID。 [验收回执](../gates/evidence/f7-local-ios-p2p-dual-ui/receipt.json)

接收应用关闭后，另一界面刷新发现列表并经原连接提交第三条 1 KiB 密文。投递回执显示进入离线邮箱。接收应用重启，恢复相同的认证设备身份并建立新端点。两次同步读到同一条消息，明确确认后再次同步为空，Docker PostgreSQL 17.12 确认对应记录已删除。 [复验命令](../../examples/host-demo/ios/README.md#ios-双界面-p2p-合同)

测试通过专用模拟器的回环 Iroh 运行，禁用公网中继与端口映射。F7 仍为 47/67。12.2 的 Android 与 iOS 界面已有本机收发回执，Harmony 完整界面和两台物理设备直连仍待验收。 [OpenSpec 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)

常规 iOS 构建也通过打开系统文件选择器、取消并返回 P2P 页面的 XCUITest。Android 双界面使用同一版服务端夹具复验通过。
