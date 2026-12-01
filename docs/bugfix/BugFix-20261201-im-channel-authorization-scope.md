# 明确应用的频道发送要求完整频道地址

兼容 HTTP 入口及消息授权服务此前只对 `channel:` 前缀校验应用。带应用 ID 的请求给出历史 `channel/` 地址时，旧授权会继续检查普通群组策略或调用无应用参数的历史仓储。使用本地 Casbin 群组策略的回归验证了合法频道、其他应用及历史入口。旧实现对明确应用的历史地址返回允许，断言 `an explicitly scoped send requires both app and channel IDs` 失败。

`mp_im::routing::authorization::scoped_channel_target` 在明确应用的调用中校验两个频道前缀。HTTP 对缺失范围的频道地址返回 400，对其他应用的频道返回 403。有效频道把应用和频道 ID 同时传给成员仓储。旧的无应用授权调用继续支持历史频道成员检查。 [共享规则](../../crates/mp-im/src/routing/authorization.rs) [HTTP 入口](../../crates/mp-server/src/api/messages.rs)

共享规则还根据活动账号、租户、成员关系和订阅判断兼容消息的收发权限。宿主提供平台映射、仓储和 Casbin 策略。回归包含实际 Actix 路由和独立 in-memory 宿主。 [宿主回归](../../crates/mp-server/src/services/message_auth.rs)
