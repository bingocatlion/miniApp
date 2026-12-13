# BF-20261203-WEB-11：聊天区跟随移动键盘可视区

## 触发与行为

聊天壳只使用 100dvh 时，软键盘可能仅缩小 VisualViewport，底部输入框仍停留在键盘后方。新增页面局部 useChatViewport，以固定定位和有效的未缩放视口高度/顶部偏移保持聊天区可见；保留同一输入节点和账号内草稿。

复用既有 followTail 规则：原在末尾才跟随新底部，阅读旧消息时保持位置。缩放、缺少 API、零/负/非有限数测量回退 CSS；连续 resize/scroll 每帧最多读取一次，卸载取消待执行帧并移除监听器。实现独立于 SDK 和认证，不读取身份数据。

## TDD 证据

- 首例实际断言失败：视口缩至 420px 时 shell.style.height 仍为空。实现后全前端 117 项通过。
- 缩放用例先得到错误 300px，而应回退 CSS；修复后 118 项通过。
- 零高度先返回 `{height:0,top:0}` 而非回退；补有效数值验证后 119 项通过。
- 批处理先没有请求任何动画帧，预期合并为一帧；补调度与卸载取消后 120 项通过。

真实 Chromium 页面复用正式 Auth/Wire2、受限数据库、持久 SDK 及实际消息，模拟手机软键盘视口信号，验证输入框边界、草稿/焦点、底部跟随、旧消息锚点、缩放回退与恢复。另复测原双向中文/已读和 55 条分页加新消息。该证据不等于真机软键盘或 WebKit 完成。

TypeScript 和生产前端构建通过；未重编 WASM。浏览器运行使用固定原生二进制与匹配迁移检查点，群请求新增迁移由独立原生合同验证。

接口及来源：`web/apps/im/docs/chat-viewport.md`、`web/apps/im/third_party/tweb/SOURCES.md`。原始日志与当前源摘要：`openspec/changes/standalone-web-im/evidence/local-chat-viewport.json`。截图：`output/standalone-web-im/mobile-keyboard-viewport.png`，已实际检查。
