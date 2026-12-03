# F3 控制台 MFA 登记入口验收

已完成 F3 2.7。本地使用受限 PostgreSQL 身份角色、Redis 7 和开发 KMS 验证了运营口令登录。受限会话访问菜单返回 1103，调用真实登记路由返回 200。相同用例在入口接入前返回 404。

控制台和租户隔离的 15 项合同通过。缓存的单节点、Sentinel 和 Cluster 合同各通过一项。

登记返回验证码应用的 URI、挑战 ID 与十个恢复码。Redis 按租户、账号和会话保存待确认挑战、密钥信封与恢复码的 Argon2id 哈希，十分钟后过期。已登记的账号无法通过登记入口覆盖已有认证器。 [接口目录](../detailed-design/api/catalog.md)

F3 已完成 **53/78**。登记确认、恢复码消费与停用属于 2.8。生产进程仍需完成控制台认证运行时配置。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
