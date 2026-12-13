# BF-20261205-WEB-164 群成员失权后保留旧操作确认

管理员在邀请确认前被降级时，旧面板保留原确认内容，只禁用提交键。权限随后恢复时，旧目标可以再次提交。真实 Chromium 界面配合受控 SDK 先复现了失权后确认仍在的状态。

收到权威名单后，网页撤销未提交且已失效的确认，过期的邀请搜索结果也会清除。面板提示用户按当前权限重新选择。已提交操作仍使用原回执结算。 [群成员确认回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-confirmation-revocation.json)
