# 窄屏群聊顶栏按空间重排

群成员、返回最新、搜索、置顶和标记未读同时出现时，单行顶栏会挤压群名。在 320 CSS 像素宽的 Chromium 中，两个操作按钮被裁出顶栏。

窄屏顶栏为标题留出可用宽度，空间不足时将操作换到下一行。桌面沿用原布局。键盘激活「返回最新」后，原时间线获得焦点，输入框保留草稿。

Chromium 与 Playwright WebKit 以 320、390 和 1280 CSS 像素检查标题、五个按钮、历史和输入框的实际边界。 [工具栏重排回执](../../openspec/changes/standalone-web-im/evidence/local-web-chat-header-reflow.json)
