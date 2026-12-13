# BF-20261205-WEB-163 群成员面板首次读取期间遗漏角色更新

群成员面板从首份名单中取得群 ID 后才开始监听。管理员在名单读取期间被降级时，首份响应可能仍显示管理员及邀请入口。Chromium 回归复现了这个状态。

使用已选会话的群 ID 先监听再读取，当前群更新使在途名单失效。临时读取失败后，名单为空，下一次有效更新可恢复显示。网页端仍使用当前账号的 SDK 读取授权名单。 [群成员更新时序回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-roster-initial-update.json)
