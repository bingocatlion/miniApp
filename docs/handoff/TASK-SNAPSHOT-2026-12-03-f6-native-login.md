# F6 原生账号登录

`POST /oauth2/native:login` 使用匿名设备会话，支持 Argon2id 口令与一次性验证码。查找前规范化手机号或邮箱。未知账号、停用账号和无效口令采用相同的响应。Auth 通过已有租户密钥服务派生限流主体，PostgreSQL 在同一账号的并发登录间共享计数。第五次失败要求 OTP，第十次锁定 15 分钟。锁定响应带 `Retry-After`，成功后清除计数。

口令或验证码通过时，Auth 在同一事务内绑定设备、退役原匿名会话并签发绑定凭据。OTP 消费随事务提交。换发只影响当前设备。现有设备挑战可在响应丢失后为已绑定设备签发同账号会话。 [认证服务设计](../detailed-design/services/mp-auth.md#11-平台原生账号sourcenative)

实现前的路由合同返回 1002。实现后本地 Docker PostgreSQL 17 下六项登录、验证码及设备会话合同通过，覆盖映射宿主拒绝、凭据格式、跨设备限流、验证码作用域、锁期与清零、禁止缓存、旧凭据拒绝及密码登录。迁移 0062 通过正向、回滚和重跑。 [路由合同](../../crates/mp-server/tests/native_login_postgres_contract_test.rs) [失败时间回归](../bugfix/BugFix-20261203-native-login-failure-time.md)

注册、验证码通知投递、SDK 交互和各平台验收继续由 F6 4.7 跟踪。
