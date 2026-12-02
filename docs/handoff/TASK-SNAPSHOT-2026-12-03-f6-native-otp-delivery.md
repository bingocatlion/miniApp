# F6 原生验证码发码和投递队列

`POST /oauth2/native:otp` 从已验证的原生宿主匿名会话取得租户和设备。请求提交邮箱或手机号及 register 或 login 用途。接口返回有效期，通过 429 和 `Retry-After` 提示发码限制。

验证码挑战与投递任务使用同一租户事务。投递任务保存经 AES-256-GCM 保护的验证码和接收地址，认证数据绑定租户、挑战、通道与到期时间。Auth 只有入队权限。清理挑战时关联投递任务一起删除。 [Auth 发码](../detailed-design/services/mp-auth.md#11-平台原生账号sourcenative) [通知设计](../detailed-design/services/mp-notify.md#5-邮件)

路由回归先在未挂载版本得到 1002。实现后本地 Docker PostgreSQL 17 的六项发码、注册、登录及 TTL 合同均通过。合同验证无效用途和映射宿主拒绝、跨设备的发码限流，以及在入队失败后同一请求可以立即重试。测试从邮件和短信任务解密取出验证码，再用原设备及用途完成验证。迁移 0063 已通过正向、回滚和重跑。 [本地合同](../../crates/mp-server/tests/native_login_postgres_contract_test.rs)

当前接口完成持久化入队。异步通知消费者、实际邮件与短信传输和 SDK 交互仍由 F6 4.7 跟踪。
