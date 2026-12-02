# F6 原生验证码发码和投递队列

`POST /oauth2/native:otp` 从已验证的原生宿主匿名会话取得租户和设备。请求提交邮箱或手机号及 register 或 login 用途。接口返回有效期，通过 429 和 `Retry-After` 提示发码限制。

验证码挑战与投递任务使用同一租户事务。投递任务保存经 AES-256-GCM 保护的验证码和接收地址，认证数据绑定租户、挑战、通道与到期时间。Auth 只有入队权限。清理挑战时关联投递任务一起删除。 [Auth 发码](../detailed-design/services/mp-auth.md#11-平台原生账号sourcenative) [通知设计](../detailed-design/services/mp-notify.md#5-邮件)

路由回归先在未挂载版本得到 1002。实现后本地 Docker PostgreSQL 17 的六项发码、注册、登录及 TTL 合同均通过。合同验证无效用途和映射宿主拒绝、跨设备的发码限流，以及在入队失败后同一请求可以立即重试。测试从邮件和短信任务解密取出验证码，再用原设备及用途完成验证。迁移 0063 已通过正向、回滚和重跑。 [本地合同](../../crates/mp-server/tests/native_login_postgres_contract_test.rs)

`native_otp_sender` 在后台进程获得 Notify 租约后，用租户密钥解开任务，调用部署配置的邮件与短信网关。挑战 ID 用于接收服务幂等。临时错误持久化退避，过期任务直接清除。租约失效时队列更新被拒绝。两个网关与凭据均配置时启用投递。 [网关接口](../detailed-design/services/mp-notify.md#5-邮件)

投递合同先在 worker 存根处失败。实现后，本地 Docker PostgreSQL 17 和回环 HTTP 验证邮件与短信各自的接收地址和验证码。邮件首次返回 503，新 worker 在 15 秒后以相同标识重试。另验证过期验证码没有发送、失效租约不能取得任务。14 项 Auth、验证码和 worker 合同全部通过。以此前提交为数据库起点，65 个核心迁移正向、回退和重跑的表结构一致。独立迁移检查验证已有任务回填，并确认旧版入队 SQL 仍可使用数据库默认值。

真实 SMTP 或短信供应商的接收确认，以及 SDK 的交互式注册和登录仍由 F6 4.7 跟踪。
