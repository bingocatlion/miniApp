# BF-20261206-WEB-257 按群核对会话打开及列表成员资格

一个群的移除通知曾使正在核验的另一个群无法打开。同一批会话列表中，仍有权限的群也会被过滤。

网页按具体群 ID 核对本次权限变化。已确认的其他群可继续打开或显示在列表。目标失权及全量群失效通知会丢弃旧群结果。旧拒绝同时按原会话引用复核，避免移除重新加入后的会话。

单测覆盖新群打开、同一批群列表和全量撤销。Chromium 与 Playwright WebKit 使用受控 SDK 核对建群完成时旧群失权的操作顺序。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-per-group-fence.json)
