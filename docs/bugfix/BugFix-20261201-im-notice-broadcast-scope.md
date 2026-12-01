# 兼容广播的记录与投递使用同一应用

旧 `ProtocolServer::broadcast_message` 把更新写入默认应用的差量，却用全局账号广播。同一个协议账号和设备连接两个应用时，另一个应用也会收到通知。以修复前的兼容宿主实测，两条连接都收到帧，`unrelated.try_recv().is_err()` 断言失败。

`mp-im::routing::broadcast` 统一账号直发、路由通知准备和频道广播。账号路径使用同一应用分配 PTS/SEQ、记录差量和选择可推送设备。频道路径按应用与频道分配并记录一次，然后逐账号扇出。平台以 `UpdatesManager` 为共享路由提供实际计数与差量队列。计数器失败的项不会生成通知帧。 [共享实现](../../crates/mp-im/src/routing/broadcast.rs) [宿主入口](../../crates/mp-server/src/messaging/protocol_server.rs)

独立合同登记同一账号和设备的两个真实 Wire2 在线目录项，比较输出包及差量写入。合同覆盖旧版字段限幅、64 位原始位置和计数器错误。宿主直接调用 `broadcast_message`，分别核对两应用的 PTS/SEQ 和在线帧。G2 纳入兼容宿主路由测试。 [独立契约](../../crates/mp-im/tests/notice_broadcast_contract.rs) [宿主回归](../../crates/mp-server/src/messaging/message_router.rs)

共享 IM 与独立网关使用真实 Redis，通过 899 项。兼容宿主通过 2 项路由、2 项旧版广播与 304 项消息 RPC 回归。基础 `mp-im/server` 锁定编译、迁移依赖边界、21 项 CI 配置合同和 13 项 OpenSpec 严格校验通过。
