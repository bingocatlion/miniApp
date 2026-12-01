# 兼容媒体、相册和转发规则移入 IM 基座

`messages.sendMedia`、`messages.sendMultiMedia` 与 `messages.forwardMessages` 原先在兼容宿主分别解析对端、装配更新和处理持久化结果。它们现在调用 `mp-im::routing::send` 的共享选择器及回执。部署到另一项目时，可通过同一接口接入原有存储与发布适配器。

发送与相册继续在写入前拒绝旧 Feed 类型。转发校验消息 ID 与 `random_id` 数量。媒体和相册由宿主核验群成员，群聊转发仍只生成发送方更新，频道转发沿用原会话快照规则。

频道重试返回批次末条的原 PTS，回执 SEQ 为零。账号媒体沿用 `UpdatePtsChanged`。新消息提交后调用原发布和会话快照回调，重试跳过此回调。新增频道重试用例在共享入口的未实现桩上实际失败。 [共享实现与用例](../../crates/mp-im/src/routing/send.rs) [宿主接线](../../crates/mp-server/src/messaging/message_ops_handlers/send.rs)

真实 Redis 下共享 IM 和网关通过 885 项，兼容宿主消息组通过 304 项。PostgreSQL 17.12 的发送事务 19 项及媒体频道 11 项逐项隔离运行，全部通过。基础 `mp-im/server` 锁定检查、迁移依赖边界及 13 项 OpenSpec 严格校验通过。
