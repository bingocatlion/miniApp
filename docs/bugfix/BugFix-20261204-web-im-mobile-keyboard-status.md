# BF-20261204-WEB-78 窄屏聊天焦点与状态反馈

在窄屏用 Enter 打开会话时，列表立刻隐藏。旧会话行不能继续持有焦点，聊天画面又没有主动接收焦点。侧栏同时承载连接状态和未读计数，隐藏后无法通过该区域得知连接恢复或其他已有会话未读增加。

聊天标题成为进入窄屏会话的焦点。Esc 返回列表时恢复当前会话行，输入法组字和内层的 Esc 处理优先。窄屏会话提供连接状态，工作区独立的未读状态区根据已确认数量播报增加。首次载入以及读取使计数下降时保持静默。连接和未读更新保留当前输入焦点。 [W3C 焦点顺序](https://www.w3.org/WAI/WCAG22/Understanding/focus-order.html) [W3C 状态消息](https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html)

Chromium 和 WebKit 使用真实页面组件、窄屏视口和受控 SDK，检查同一会话往返、草稿、断开恢复及同一未读数再次增加。读屏设备实际发声另行验收。 [可访问性回执](../../openspec/changes/standalone-web-im/evidence/local-web-chat-accessibility.json)
