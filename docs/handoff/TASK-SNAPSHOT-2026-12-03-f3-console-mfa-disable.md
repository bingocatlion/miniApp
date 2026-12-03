# F3 控制台 MFA 停用验收

F3 2.8 已完成。MFA 停用验证当前口令和未使用的 TOTP。运营账号、租户 Owner 和活跃开发组织 Owner 无法自行关闭 MFA。停用后，原会话签发 `mfa=false` 的替换令牌，账号的密钥信封、恢复码哈希和旧 TOTP 步在同一事务中清除，其他已通过 MFA 的会话被吊销。 [接口目录](../detailed-design/api/catalog.md)

本地 Docker PostgreSQL 和 Redis 合同验证了角色继承、错误口令、旧验证码重放、五次失败阻断、五分钟边界、数据库失败后的重试、旧访问令牌及刷新令牌的处理。迁移 `0075` 从 `427dc542` 升级，回滚再升级得到相同的 2710 行结构指纹。

13 项控制台合同和 2 项 TOTP 单元测试通过。

F3 已完成 **54/78**。控制台生产装配、登出和凭据变更引发的会话撤销在 2.5 跟踪，MFA 审计在 2.9 跟踪。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
