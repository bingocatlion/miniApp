# BF-20261205-WEB-171 会话文字对比度偏低

会话预览、未读数、消息时间和发送提示等小字号文字与背景过于接近。回归从实际桌面样式测得十处文字对比度为 2.27:1 至 3.57:1。

聊天界面调整了强调色、辅助文字和消息时间配色。桌面及窄屏回归覆盖选中与未选中会话、未读数、用户名、连接状态和输入提示，并按照 4.5:1 阈值检查实际计算颜色。 [文字对比回执](../../openspec/changes/standalone-web-im/evidence/local-web-chat-text-contrast.json) [W3C 文字对比度](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)
