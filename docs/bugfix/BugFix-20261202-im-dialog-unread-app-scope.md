# 兼容会话未读标记按应用隔离

旧的手动未读标记读写共用账号隐私规则列表。应用 A 标记私聊后，应用 B 能读取并清除该标记。列表整体读写也会覆盖另一台设备刚改动的不同会话。群或频道的成员校验使用了无应用参数的查询。 [RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/dialogs.rs)

两条 RPC 以连接的生效应用授权对端和父对端，并使用相同范围读写标记及推进账号 Updates。对端、文件夹、标记键和回执编码由 `mp-im::routing::dialog_unread` 提供。PostgreSQL 在租户事务内逐条写入，ScyllaDB 同样使用应用和账号的标记分区。 [共享接入](../../crates/mp-im/src/routing/dialog_unread.rs)

默认应用继续读取原隐私规则记录。新值或清除标记优先于同键历史值，其他应用读写各自的分区。PostgreSQL 迁移 0137 增加标记表，使用租户与应用的组合外键。服务角色策略由现有迁移工具统一安装。 [数据库迁移](../../db/migrations/im/2026-12-02-000137_0137_im_dialog_unread_marks/up.sql)
