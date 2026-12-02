# F7 12.1 Harmony 宿主账号绑定

2026-12-02 已完成宿主账号绑定和应用会话关闭接口。ArkTS 包装经 NAPI 和 C ABI 调用实际 Rust SDK，复用既有启动票据、设备证明和账号生命周期。一份容器票据关闭后，相同 App ID 的其他有效会话可继续使用。解绑和账号退出分别撤销对应范围内的票据及会话。

基线在有效票据下缺少 `bindApp`。修复后，macOS Node 使用实际包装和签名验真的回环 Auth 夹具验证成功绑定、跨 App 1302、签名失败 9020、关闭中拒绝、退出、解绑及待签名时的关闭。当前构建的依赖图无 `mp-im-protocol`。 [验收回执](../gates/evidence/f7-local-harmony-app-session-8f7744f9/receipt.json)

12.1 后续需接入可选 Wire2，在同一绑定上验证双账号收发和离线补齐。Harmony 打包和设备验收需 ETS SDK、Hvigor、Dimina HAR 与可用设备或模拟器。 [F7 任务清单](../../openspec/changes/f7-host-integration-harmony/tasks.md)
