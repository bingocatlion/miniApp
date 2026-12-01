# 兼容文本发送规则移入 IM 基座

兼容 `messages.sendMessage` 的请求解析、投递目标、更新和回执原先随 `mp-server` 编译。现在由 `mp-im/server` 提供。兼容宿主调用同一实现，继续注入现有持久化、群成员权限、会话快照及审计接线。

首次成功发送使用事务返回的更新和 SEQ。幂等重试返回原消息 ID、时间和零 SEQ，跳过提交后发布与快照更新。私聊的回执对端随接收账号变化，发送方和对端都沿用连接应用。频道更新保留 `UpdateChannelTooLong`。 [共享实现](../../crates/mp-im/src/routing/send.rs)

新增空白文本回归在 `mp-im` 的未实现桩上实际运行并失败。共享回归还验证应用范围、原回执字段与幂等重试的回调边界。 [兼容事务用例](../../crates/mp-server/tests/im_send_atomic_postgres_test.rs)

真实 Redis 下共享 IM 和网关通过 883 项，兼容宿主消息回归通过 304 项。PostgreSQL 17.12 的发送事务 19 项及媒体频道 11 项全部通过。整组本机实库验证曾耗尽磁盘，复验逐项运行已编译的测试二进制，由夹具在下一进程回收已退出进程创建的测试库。基础 `mp-im/server` 锁定检查、源码迁移依赖边界及 13 项 OpenSpec 严格校验通过。
