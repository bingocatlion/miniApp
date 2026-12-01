# Wire2 账号会话 RPC 接入共享 IM 基座

兼容网关用 `mp-im::protocol::account_session` 处理 `auth.logout`、`auth.logOut` 和 `account.setAuthorizationTTL`。`AuthLogoutHandler` 和 `UkAuthLogoutHandler` 共享同一个会话撤销接口，分别生成空应答和 TL `auth.loggedOut`。`AccountSetAuthorizationTtlHandler` 先从连接取得授权坐标，核对活跃租户与应用映射，再解码并把更新交给授权策略服务。 [共享实现](../../crates/mp-im/src/protocol/account_session.rs)

兼容宿主把原 `AuthService` 和授权策略聚合接到共享接口。撤销事务、两条 outbox 意图、应用映射和 TTL 存储使用原仓储。应答在撤销持久化成功后生成，失败继续返回原错误。网关的注册元数据和方法编号沿用原值。迁移宿主可按同一接口接入自己的会话和策略存储。 [宿主适配](../../crates/mp-server/src/messaging/auth_handlers.rs)

独立契约在未实现接口时失败，接线后覆盖缺少授权、撤销失败、两种登出应答、应用不匹配优先于错误载荷，以及 TTL 写入范围。专用 G2 加入兼容宿主的账号处理器合同。 [独立契约](../../crates/mp-im/tests/account_session_contract.rs) [远端配置](../../.github/workflows/im-g2.yml)

真实 Redis 下的共享 IM 与网关套件 897 项通过。兼容宿主 29 项账号和 304 项消息回归通过。PostgreSQL 17 上的四项 WebSocket 合同验证登出确认后关闭、outbox 故障时回滚并保留连接、有效 TTL 只写当前应用，以及无效 TTL 返回 400 且不写入。基础 `mp-im/server` 锁定构建、迁移依赖边界、21 项 CI 配置合同和 13 项 OpenSpec 严格校验通过。

`6dddafe4` 的远端兼容清单仍在宿主文件查找两个已迁移的登出实现。清单改为从共享处理器检查网关会话绑定、持久撤销和两种应答的先后顺序，同时检查宿主装配、逐会话撤销、HTTP 登出和禁止宽范围撤销。修复后本地 RPC 清单 17 项通过。 [远端失败记录](https://github.com/bingocatlion/miniApp/actions/runs/46595816649/job/142464529116) [源码合同](../../crates/mp-server/tests/rpc_stub_inventory_contract_test.rs)
