# 中文候选键误退出窄屏聊天或取消回复

输入法完成组字之后仍可能有带键码 `229` 的候选键。聊天输入区已有 Enter 保护，处理 Esc 的会话外层和回复表单只检查是否正在组字，因此会提前返回列表或取消回复。

三个入口现在共用输入法按键判定。普通 Esc 仍可取消回复目标或返回列表，Shift+Enter 继续换行，普通 Enter 走现有 SDK 发件箱。

干净 Docker 场景通过两个真实登录账号核对多行正文、相同消息序号、只送达一条及已读。Chromium 使用 DevTools 开始并提交组字，Playwright WebKit 重放组字结束和候选按键。回复目标用受控 SDK 单独回归。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-composer-ime.json) [Chromium DevTools Protocol 输入协议](https://chromedevtools.github.io/devtools-protocol/tot/Input/#method-imeSetComposition) [Playwright CDP 支持范围](https://playwright.dev/docs/api/class-browsercontext#browser-context-new-cdp-session)
