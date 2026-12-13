# 取消附件卡片读取后恢复键盘焦点

在消息中的附件卡片上按 Enter 发起预览或下载，再选择「取消读取」。原逻辑仅尝试聚焦查看器内的「下载原文件」。从卡片发起读取时查看器尚未打开，取消按钮移除后焦点丢失。

每次文件读取记录发起该次操作的按钮。取消终止读取并回到原按钮。读取期间用 `aria-disabled` 暴露忙碌状态，重复点击由当前请求拦截。取消后迟到的字节不会打开查看器或启动下载。

Chromium 修复前在「取消后应返回发起按钮」的断言失败。修复后 Chromium 和 Playwright WebKit 都通过卡片读取取消、重新预览、原文件下载、读取授权撤回及关闭预览后的焦点恢复。附件字节使用受控 SDK 测试数据。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-card-cancel-focus.json)
