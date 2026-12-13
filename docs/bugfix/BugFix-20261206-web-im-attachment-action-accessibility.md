# BF-20261206-WEB-237 附件操作缺少文件名上下文

同一会话中的预览和下载按钮共用操作文字。按键盘从一个附件移向另一个附件时，控件没有指向文件名的可访问描述。读取状态也只有通用文字。修复前，附件卡测试复现了聚焦预览按钮时可访问描述为空。

卡片按钮通过 `aria-describedby` 关联同一卡片的文件名。查看器按钮关联当前对话框标题。读取状态区在读取前挂载，读取时包含文件名，完成或取消后清空。失败提示也包含对应文件名。 [W3C 可访问描述](https://www.w3.org/WAI/ARIA/apg/practices/names-and-descriptions/#describingtechniques) [W3C 状态区域](https://www.w3.org/WAI/WCAG22/Techniques/aria/ARIA22.html)

双引擎回归核对两个文件的键盘焦点、描述、状态文本、取消和复位。Chromium 另验证实际可访问性树。macOS WebKit 按 Option-Tab 的键盘导航路径移动到下载按钮。VoiceOver 发声仍待独立验证。 [Apple Safari 键盘快捷键](https://support.apple.com/guide/safari/keyboard-shortcuts-and-gestures-cpsh003/mac)
