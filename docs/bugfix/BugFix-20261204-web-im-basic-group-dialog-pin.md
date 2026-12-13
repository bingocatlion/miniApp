# 独立 Web IM 普通群置顶

普通群的会话菜单没有置顶入口。实际 Auth 和独立 WSS 网关对当前普通成员的 `messages.toggleDialogPin` 请求也返回 `400 PRIVATE_DIALOG_REQUIRED`。

- 群置顶保存于发起账号的当前成员记录。网关锁定成员身份后提交置顶和账户 SEQ。群置顶与私聊共用顺序，重复设置保持原位。私聊重排跳过已被群占用的顺序。
- 离群与移除事务向目标账号写入清除状态。因此，设备即使同时错过移除和重新加入，也不会恢复上一段成员身份的置顶。
- 原生 SQLite、redb 和浏览器存储源码在分页前合并私聊与群的置顶状态。网页更新已确认的顺序，并在失去访问权限时移除对应会话。新 WASM 构建仍暂停。

真实 Auth、WSS 和 PostgreSQL 验证三个账号、同一成员的三台设备、完整群 ID 和权限变化。两种浏览器通过受控 SDK 验证窄屏键盘操作。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-basic-group-dialog-pin.json)
