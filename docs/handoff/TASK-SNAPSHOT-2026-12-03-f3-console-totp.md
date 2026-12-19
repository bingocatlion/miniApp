# F3 控制台登录 TOTP 验收

已登记的账号通过控制台登录路由提交 TOTP 时，服务解开 KMS 信封，并校验当前 30 秒步及相邻两步。数据库在同一事务内核对口令证明和密钥信封，更新挑战、记录已用时间步并签发会话。挑战累计失败五次后，正确验证码也要等到挑战到期才可重新验证。 [身份服务设计](../detailed-design/services/mp-identity.md#4-mfa--totp)

按 RFC 6238 附录 B 验证全部 SHA-1 向量、六位数字格式与前后一步边界。本地 Docker PostgreSQL 17.12 和开发 KMS 验证了五次失败锁定、挑战过期、同一 TOTP 并发只签发一个会话，以及签发失败后能重试。TOTP 单元测试及控制台登录、刷新和路由共 13 项通过。迁移 `0072` 回滚再升级得到相同的 2702 行结构指纹。 [RFC 6238 附录 B](https://www.rfc-editor.org/rfc/rfc6238#appendix-B)

F3 已完成 **52/78**。本阶段完成口令登录路径中的 TOTP 验证。MFA 登记、恢复码、独立验证、停用接口及生产配置仍待完成。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
