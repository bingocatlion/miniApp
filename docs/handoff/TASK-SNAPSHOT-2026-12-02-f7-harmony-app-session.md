# F7 12.1 Harmony 宿主账号绑定

2026-12-02 已完成宿主账号绑定和应用会话关闭接口。ArkTS 包装经 NAPI 和 C ABI 调用实际 Rust SDK，复用既有启动票据、设备证明和账号生命周期。一份容器票据关闭后，相同 App ID 的其他有效会话可继续使用。解绑和账号退出分别撤销对应范围内的票据及会话。

基线在有效票据下缺少 `bindApp`。修复后，macOS Node 使用实际包装和签名验真的回环 Auth 夹具验证成功绑定、跨 App 1302、签名失败 9020、关闭中拒绝、退出、解绑及待签名时的关闭。当前构建的依赖图无 `mp-im-protocol`。 [验收回执](../gates/evidence/f7-local-harmony-app-session-8f7744f9/receipt.json)

可选 Wire2 切片随后开放 `AppSession.im()`、发件箱状态、私聊历史和可取消的消息订阅。真实 Auth、隔离 PG17 与 WSS 验证两个本机 Harmony NAPI 宿主在线互发两条、网络断开后补齐五条、历史序号一致及退出后旧句柄失效。常规无 IM 切片单独复验。 [Wire2 回执](../gates/evidence/f7-local-harmony-wire2-2c714f4d/receipt.json)

`real-im` 已按 OHOS API 13 工具链交叉链接 `arm64-v8a` 和 `x86_64`。两份 `.so` 的 ELF 架构、动态依赖和 SHA-256 已核对。12.1 仍需完成 Harmony 界面和双设备验收，打包需要 ETS SDK、Hvigor 和 Dimina HAR。 [F7 任务清单](../../openspec/changes/f7-host-integration-harmony/tasks.md)
