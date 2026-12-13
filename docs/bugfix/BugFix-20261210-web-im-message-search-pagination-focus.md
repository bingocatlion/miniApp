# BF-20261210-WEB-265 消息搜索分页焦点

窄屏用户聚焦「继续查找」并按 Enter。末页有新的匹配时，旧界面直接移除该按钮，Chromium 实测焦点没有落到新结果上。回归在结果已渲染后实际检查 `document.activeElement`，获得 `false !== true`。

分页时保留可聚焦的继续按钮，重复激活由既有请求状态拦截。失败时可直接按 Enter 重试原游标。最后一页渲染后，如果用户仍聚焦继续按钮，页面先聚焦该页首个新结果或搜索框，再去掉继续按钮。用户移开的焦点不受影响。

浏览器回归从空页开始，覆盖分页失败、同游标重试、下一空页及最后一页的新匹配。再次按 Enter 定位原消息后，仍保留原草稿及已读游标。网关读取由受控 SDK 提供，真实 Wire2 浏览器搜索仍待生成包。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-message-search-pagination-focus.json)
