# F3 控制台持久化刷新会话验收

控制台使用 `mp_identity.console_session` 保存稳定 `sid`，使用 `mp_identity.console_refresh_token` 保存 `mpcr_` 的 SHA-256 摘要。每次刷新先锁定会话，再读取令牌消费状态。成功时消费旧摘要、保存新摘要并更新最后使用时间。旧令牌重用时，先提交整会话吊销，再返回 1102。JWT 验证适配器通过同一数据库会话目录检查 `sid`。 [身份服务设计](../detailed-design/services/mp-identity.md#3-authservice-与按-audience-的-jwt)

本地 Docker PostgreSQL 17.12 完成 30 项测试，覆盖控制台认证、历史刷新会话、OAuth 和租户隔离。新增合同使用受限 `mp_identity_app` 登录，验证库内只存两个 32 字节摘要、跨租户与跨面拒绝、并发只有一次轮换、插入失败回滚、空闲期限和绝对期限。模拟实例重建后，旧令牌重用状态仍然有效，后继 refresh 和已签发的 JWT 均返回 1102。

迁移 `0067` 从上一提交 `d9578bd2` 升级，数据库权限和 RLS 重复应用后保持一致，回滚并重新升级得到相同的 2693 行结构指纹。增量规则、迁移锁、OpenSpec 严格校验和 SDK 生成物检查通过。启用 IM 特性的独立目录编译通过。详细设计全量检查仍报告两个既有的 C ABI 回调目录不匹配。

F3 进度为 **49/78**。已验收持久化签发和轮换。生产控制台仍待接入登录与刷新 HTTP 路由、MFA、登出和改密吊销。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
