# 兼容网关按 ID 找回窗口外的消息

`messages.getMessages` 原先只扫受限的最近记录。PostgreSQL 的账号消息查询还使用默认应用。非默认应用的已发送消息可能无法通过已知协议 ID 查到，较旧的群组或频道记录也可能超出窗口。

共享查询处理器从认证连接读取应用和账号，按请求顺序去重，先保留最近查询找到的结果。未命中 ID 交给现有的应用索引。宿主对索引返回行复核应用，按发件人、私聊接收方或现有的群组与频道可见性查询过滤。最近路径继续读取没有原生索引的旧记录。

宿主红灯回归用同账号在另一应用的 500 条较新记录复现旧消息漏查。共享测试先触发 `not yet implemented: shared scoped message lookup`。修复后的共享套件通过 871 项，兼容宿主消息 RPC 通过 304 项，包含窗口外私聊、群组与频道以及无关记录过滤。 [宿主回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/history_queries.rs)

PostgreSQL 17.12 隔离合同通过 9 项。实际处理器使用 `ab_im_app`，两个租户应用有相同协议 ID。请求应用 401 时只返回其已授权的发送记录，同应用不相关的记录也被过滤。 [实库回归](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)
