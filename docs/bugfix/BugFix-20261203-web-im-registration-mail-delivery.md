# BF-20261203-WEB-48 注册验证码邮件派发

Auth 将注册验证码与邮件任务写入 PostgreSQL，Notify 的 `mail_sender` 角色尚无启动装配和 SMTP 发送器。本地测试曾直接从队列读取验证码，实际 SMTP 链路仍缺失。

新增发送器复用 worker 租约、事务栅栏和 Notify 数据库角色。迁移 0060 登记两种系统模板及领取索引。发送成功以 SMTP 服务器接受为准，过期和永久拒绝不再重试。邮件终态清除队列中的验证码明文，重试复用同一个 `Message-ID`。

受限 PostgreSQL 与回环 SMTP 验证原生进程启动、实际收件、重试、过期和退信，原生 Auth 和 outbox 合同回归通过。正式环境送达继续验收。 [邮件派发回执](../../openspec/changes/standalone-web-im/evidence/local-native-registration-mail.json)
