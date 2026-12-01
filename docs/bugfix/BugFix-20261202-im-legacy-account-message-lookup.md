# 非默认应用的旧消息按 ID 查询

早期私聊可能只在元数据保存 `protocol_message_id`。兼容网关的账号最近记录曾从默认应用读取。连接应用不同且原生索引缺少该 ID 时，发送方无法用 `messages.getMessages` 查回近期记录。

PostgreSQL 最近账号查询在 `TenantTx::run_for_app` 内执行。查询限定映射租户、连接应用和有效内容，再选取发送记录及收给当前账号的私聊。按创建时间和 UUID 排序后取前 500 条。账号私聊分页复用相同谓词。

观测仓储转发新查询。宿主继续用 `mp-im` 校验群和频道可见性，索引补查只处理剩余 ID。未实现原生账号窗口的适配器继续走兼容读取。

## 回归

用受限角色从应用 401 查询，旧实现只返回 `55`，缺少元数据中的 `58`。修复后按请求顺序返回 `58`、`55`，应用 402 的同 ID 和其他私聊均被排除。合同同时验证原生查询带有租户谓词。

用同一组测试程序在全新本机 PostgreSQL 17.12 实例复跑，兼容消息 RPC 321 项和租户合同 19 项全部通过。

[实库合同](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs) [宿主查询](../../crates/mp-server/src/messaging/message_ops_handlers/queries.rs)
