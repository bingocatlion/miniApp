# 聊天输入区与移动可视区

`src/chat/useChatViewport.ts` 提供页面局部 React Hook。调用时返回 `{ height, top } | undefined`，数值为 CSS 像素，可以直接传给采用固定定位的聊天壳 `style`。没有视觉视口 API、用户正在缩放，或测量为零、负值、非有限数时返回 undefined，由既有 `100dvh` CSS 接管。

```tsx
const viewport = useChatViewport();
return <div className="chat-shell" style={viewport}>{children}</div>;
```

Hook 初次读取视口，并监听 VisualViewport 的 resize/scroll。连续事件每浏览器帧最多读取一次；卸载时移除两个监听器，取消待执行帧。状态仅控制布局，不存储消息、草稿、凭据，也不重新创建 SDK 会话。

PrivateChatWorkspace 在布局提交后复用原有滚动策略：原来跟随末尾时继续显示最新消息；阅读旧消息时保留滚动位置及分页锚点。输入 DOM 保持同一实例，因此缩放、键盘展开及收起不会主动转移焦点或发送消息。

样式使用固定定位及可视高度，普通桌面和不支持 API 的浏览器仍采用现有布局。键盘可能引起 visualViewport.offsetTop 变化，该偏移也用于壳的 top。真实浏览器测试使用生产 React 视图、Auth、Wire2、SDK 和已提交消息，仅替换视觉视口信号来模拟桌面 Chromium 无法弹出的手机软键盘。

工具栏在窄视口空间不足时自动换行，为会话标题保留宽度。Chromium 与 Playwright WebKit 用实际聊天布局和受控 SDK 检查了 320、390 和 1280 CSS 像素宽度。群成员、返回最新、搜索、置顶和标记未读同时显示时，标题及按钮完整位于顶栏内。桌面操作保持一行。 [工具栏重排回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-chat-header-reflow.json)

当聊天壳的可视高度不超过 480px，待发附件列表和文本输入各最多占可视高度的 20%。附件列表可独立滚动，多行文本由原生文本框滚动。340px 可视区内顶栏换行时仍为添加附件和发送按钮留出空间。收起键盘后恢复普通尺寸。 [短视口回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-composer-resize-tail.json)

输入区内容改变时间线高度时，时间线仍沿用当前阅读状态。停在末尾时继续显示最新消息，主动向上翻阅时保持阅读位置。浏览器回归模拟软键盘打开后粘贴待发附件、翻阅旧消息、移除附件和收起键盘。 [输入区调整回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-composer-resize-tail.json)

会话搜索和消息输入获得键盘焦点时，外框显示 2 CSS 像素的实线。强制颜色模式使用浏览器的系统配色。桌面可以从新建会话按钮按 Tab 进入搜索，窄屏进入会话后可以通过标题后的跳转链接到达输入框。 [焦点回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-keyboard-focus-indicators.json)

普通输入框的辅助技术描述包含 Enter 发送与 Shift + Enter 换行。开始发送后，快捷键说明仍关联当前输入框，单独的状态区域播报当前会话的发送进度。编辑框提供 Enter 保存、Shift + Enter 换行和 Esc 取消说明。保存或取消后返回普通草稿。 [输入区回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-composer-accessible-instructions.json)

用键盘加载更多会话时，分页按钮在请求期间保留焦点。失败后可以原地重试，筛选后空页可以继续加载。出现新的可见会话时焦点进入第一条会话，分页结束且没有新匹配项时回到列表。等待期间用户主动移走的焦点会保留。 [分页焦点回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-dialog-page-focus.json)

窄屏阅读旧消息时，返回会话列表会记录当前消息序号和它在时间线中的偏移。重新打开同一会话时先核验授权并刷新已加载的历史，再恢复阅读锚点。列表期间收到的新消息会同步到时间线，回到历史位置时保留其未读状态。主动切换会话会结束前一个恢复操作。 [历史恢复回执](../../../../openspec/changes/standalone-web-im/evidence/local-web-retained-history-resume.json)

## 已覆盖范围

- 视口收缩和顶部偏移、草稿/焦点保留。
- 用户缩放时回退 CSS，恢复正常比例后继续追踪。
- 零/负/NaN/Infinity 测量回退与恢复。
- 逐帧合并、卸载取消及监听器清理。
- Chromium 真实页面中的输入框边界、底部跟随和旧消息锚点。
- Chromium 与 WebKit 的首个 Tab 焦点、“跳转到会话列表”键盘激活、窄屏会话往返和草稿保留。登录壳与聊天页的跳转链接均显式声明 `tabIndex=0`，使 WebKit 的常规 Tab 可以定位。 [浏览器兼容回执](../../../../openspec/changes/standalone-web-im/evidence/local-browser-keyboard-compatibility.json)

真机软键盘继续验收。共享 WASM 仍复用暂停前的生成包。早期 Chromium 合成视口信号的回执为 `openspec/changes/standalone-web-im/evidence/local-chat-viewport.json`，截图为 `output/standalone-web-im/mobile-keyboard-viewport.png`。
