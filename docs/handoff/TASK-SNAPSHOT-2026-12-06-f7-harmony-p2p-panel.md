# F7 12.2 Harmony P2P 会话控制器

ArkUI 页面的监听、发现、连接、发送、收件和邮箱操作由同一个控制器驱动。发现列表按已认证端点更新，切换目标失败时界面和实际连接继续指向之前的设备。页面退出后，未完成的 SDK 操作停止更新页面快照。16 项演示测试通过。 [设备切换修复](../bugfix/BugFix-20261206-f7-harmony-p2p-peer-switch.md)

两个独立授权的 macOS NAPI 进程运行同一个控制器，经本机 Auth、Wire2 WSS、Iroh 和 Docker PostgreSQL 17.12，分别向对方发送一条 1 KiB 密文并核对端点、trace ID 和完整载荷。接收方关闭后，发送方发现端点下线并投递离线消息。接收方重开后同一条密文可重复同步，确认后再次同步为空，数据库核实记录已删除。会话适配器与原生 SDK 直接调用合同也通过。 [验收回执](../gates/evidence/f7-local-harmony-p2p-panel/receipt.json)

使用 OpenHarmony Native SDK 5.0.1.111 交叉链接当前版本的 `arm64-v8a` 和 `x86_64` SDK ELF，核对原生符号并装配四模块 DevEco 工程。本机 HDC 未检测到设备，已安装的 SDK 只有 `native` 和 `toolchains`。F7 保持 47/67。ArkUI 画面、HAR/HAP 和两台物理设备直连仍待验收。 [复验命令](../../examples/host-demo/harmony/README.md#宿主-p2p)
