# BF-20261205-WEB-145 会话内搜索的中文输入和键盘操作

会话内搜索在中文组字期间触发表单提交时，会调用 SDK 搜索半成品。修复前的回归捕获到一次 `searchMessages('dm:41:42', '关键', undefined)`。在旧版 WebKit 等浏览器中，确认候选字的 Enter 可能在组字结束后仍报告键码 229。

会话搜索复用联系人、建群和邀请已有的键盘逻辑。组字中拒绝提交，键码 229 的候选 Enter 保留给输入法。正常 Enter 搜索，方向键在关键词和已加载结果之间移动，Enter 按完整序号定位选中消息。

在 Chromium 与 Playwright WebKit 的 390px 窄屏，用生产页面和受控 SDK 复验两次候选输入没有请求。正常查询空页后继续查找，选中较早的匹配后聚焦真实序号对应的消息，原草稿与已读位置保持。现有 WASM 仍缺少网页搜索导出，网页直连网关的搜索待新版 WASM。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-message-search-keyboard.json)

完整 WebKit 回归还发现附件取消读取用例偶发在夹具挂载前调用控制方法。用例先等待附件卡片可见，再触发延迟读取。原有取消、迟到字节和焦点断言继续执行。
