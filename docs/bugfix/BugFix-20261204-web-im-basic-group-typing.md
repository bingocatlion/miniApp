# 独立 Web IM 普通群输入状态

普通群页面没有渲染输入提示，独立网关对群目标返回 `400 direct typing peer is required`。SDK 的零位置输入路由也只处理私聊。

- 独立网关用现有群成员事务核对发送权限、当前接收人和应用范围。Redis 一次传递一组接收人，避免群人数超过实时队列深度时漏掉后续成员。
- SDK 分发零位置的群输入更新，保留完整的群 ID、发起者 ID 及开始或取消。网页为每位成员单独保留到期时间，并在失权后清除提示。
- 真实 Auth、WSS 和两台独立网关联验验证邀请后的投递、移除后的拒绝及持久游标不变。Chromium 和 Playwright WebKit 的窄屏受控验收验证多人输入、取消、草稿保留和失权清理。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-basic-group-typing.json)
