# BF-20261129-93 · 原生绑定的私聊历史

原生绑定的 `AppSession.im()` 可发送消息和读取回执，但生成的 Swift 与 Kotlin 客户端缺少历史读取入口。新增 UDL 合同复现了 `bound native ImClient lacks history`。

`ImClient.history` 由当前绑定账号解析私聊参考号，再走核心 Wire2 的历史权限与缓存覆盖校验。支持最新页和三个互斥的序号锚点。消息序号、作者 ID 和随机 ID 在原生类型中保留 64 位。完整记录使用 `StoredMessage` 的 ProtoJSON，UI 可直接读取当前显示文本。

应用主动暂停或遇到可恢复的承载断开时，已认证的缓存范围仍受当前应用绑定和票据的授权约束。协议撤销清理授权，宿主退出、解绑或票据失效均拒绝应用句柄的历史读取。

Wire2 协议 442 项库测试通过。原生绑定通过 173 项库测试和 2 项宿主合同。Swift 与 Kotlin 的调用样例均通过编译。测试覆盖更大的序号、负随机 ID 和编辑后的显示文本。 [接口说明](../detailed-design/sdk/bindings.md)

本地 PostgreSQL 17 与 WSS 合同验证原生双宿主的历史分页、五条离线消息的内容和顺序，以及暂停后的同页缓存读取。测试同时验证无关会话、无效分页位置和退出后的新旧句柄被拒绝。独立 TCP 断链合同在重连前读取已覆盖的历史，重连后核对 SQLite 的五条新消息和 PTS 增量。 [实库合同](../../crates/mp-server/tests/im_platform_device_id_postgres_test.rs)
