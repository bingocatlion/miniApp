# 账号内容已读使用当前应用的位置

仍注册的 `messages.readMessageContents` 对当前应用更新内容元数据并写入差量队列。修复前，位置来自默认应用的账号计数器。因此当前应用已到 PTS 4 时，新回执没有返回预期的 PTS 5。

共享库从认证连接确定应用、账号和设备。宿主按同一范围分配位置、写入内容已读标记并发布更新。回包和更新沿用兼容协议的字段宽度、消息列表和 `pts_count`。

在相同账号的两个应用中预置 PTS 1 和 4，发起者收到 PTS 5，并从 PTS 4 补出内容已读更新。默认应用保持 PTS 1，差量为空。共享套件通过 870 项，兼容宿主消息 RPC 通过 302 项，含既有提及与表情反应已读回归。 [宿主回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/read_state.rs)

兼容网关的 `channels.readHistory` 和 `channels.readMessageContents` 保持 D10 退役状态。它们的直接 Rust 回归与实际注册的账号内容已读入口分别验收。 [注册合同](../../crates/mp-server/src/messaging/message_ops_handlers/tests/registration.rs)
