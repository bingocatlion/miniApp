# 会话搜索和消息输入的键盘焦点

## 复现

使用 Chromium 启用强制颜色，打开已登录的会话界面。从新建会话按 Tab 后，搜索框得到实际焦点，容器的轮廓样式为 `none`。两个输入框都关闭了默认轮廓，改用容器阴影提示焦点。强制颜色模式会取消这类阴影。 [W3C 焦点可见说明](https://www.w3.org/WAI/WCAG22/Understanding/focus-visible.html)

## 修复与核验

容器在 `:focus-within` 时绘制 2 CSS 像素实线。普通配色沿用聊天强调色，强制颜色下浏览器提供系统配色。桌面和 390px 窄屏均使用 Tab 进入搜索，通过会话中的跳转链接进入输入框。回归同时核对真实焦点、轮廓样式与背景对比度。辅助技术实际发声仍待验收。 [本地回执](../../openspec/changes/standalone-web-im/evidence/local-web-keyboard-focus-indicators.json)
