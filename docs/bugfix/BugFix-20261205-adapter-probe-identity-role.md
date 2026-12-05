# 适配器验收的身份角色

本机复跑 `analytics-parity` 六组测试目标时，真实 API 进程在装载 Casbin 策略目录期间以 `permission denied to set role "mp_identity_app"` 退出。适配器夹具的登录角色已有 `mp_identity_readonly`，生产启动的租户目录查询还通过 `SystemScope::IdentityLookup` 切换到 `mp_identity_app`。

`serving_database` 为一次性 PostgreSQL 测试库中的独立登录补齐该角色成员关系。测试进程仍使用受限登录，Casbin 启动完成后才验证 ClickHouse 的就绪、断线与恢复响应。

本机 Docker 的完整 `analytics-parity` 命令通过六组共 22 项，零失败、零忽略。真实 API 在 ClickHouse 离线启动、断线和重连期间的 HTTP 就绪响应符合预期。两种后端的六项查询对照、PostgreSQL outbox 去重和 flusher 恢复也通过。 [本机验收回执](../gates/evidence/f4-analytics-parity-compose-20261205/receipt.json)
