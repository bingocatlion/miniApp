# 频道已读位置随当前应用分配

兼容 `channels.readHistory` 原先用默认应用的频道计数器分配位置，再把更新写入连接所属应用。非默认应用已有频道位置时，这会让新回执使用旧位置，客户端从自己的位置拉差量时可能漏掉两条已读更新。

共享频道已读处理器根据连接上下文建立应用与频道范围。兼容宿主用该范围核对仓储并分配频道 PTS。收件箱已读与内容已读继续依次入队，已应用的请求直接返回成功。频道差量与其他兼容处理器共用频道选择器。

修复前，用同一个频道 ID 在默认应用预置 PTS 1、当前应用预置 PTS 4。调用当前应用的 `channels.readHistory` 后，默认应用错误推进到 3。共享合同从 `not yet implemented: shared channel read history` 进入已实现路径，验证在当前应用使用 PTS 5 和 6，默认应用保持 PTS 1。

兼容宿主分别使用旧版内存队列和共享存储契约的内存实现验证。共享存储从 PTS 4 返回两条更新和页尾 PTS 6，默认应用返回空差量及 PTS 1。共享库通过 869 项，兼容消息 RPC 并行通过 301 项。 [宿主回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/read_state.rs)

上述回归直接调用兼容 Rust 处理器。按 F5 D10，当前 Wire2 网关将 `channels.readHistory` 和 `channels.readMessageContents` 视为退役方法。 [退役合同](../../crates/mp-server/src/messaging/message_ops_handlers/tests/registration.rs)
