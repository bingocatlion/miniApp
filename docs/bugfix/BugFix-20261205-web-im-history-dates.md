# 聊天历史跨天难以区分消息日期

编号 `BF-20261205-WEB-180`。影响私聊和普通群历史。

气泡只显示时分时，跨天历史缺少能快速识别和导航的日期。日期标题按相邻已确认消息的本地日历变化产生，可用辅助技术按标题导航。原消息仍按完整服务端序号排列，撤回占位保留原日期，分页和引用定位仍按原消息节点计算。

Chromium 的旧版回归在跨午夜场景中读到零个日期标题。修复后的 Chromium 与 Playwright WebKit 使用 Asia/Shanghai 和 390px 视口，覆盖 UTC 同一天的本地午夜、首条跨日消息已撤回、前插覆盖同一天的历史以及滚动偏移保留。 [跨日历史回执](../../openspec/changes/standalone-web-im/evidence/local-web-history-dates.json)
