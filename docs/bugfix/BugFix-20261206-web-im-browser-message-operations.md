# 完整浏览器矩阵纳入会话管理

原矩阵能调度登录、私聊回复、群聊和附件等用例，遗漏网页会话管理。缺少编辑、回应、转发、撤回、搜索、置顶、手动未读和输入状态的 SDK 仍可通过预检。

新增独立用例并接入 Chromium 和 Playwright WebKit 的完整矩阵。用例通过浏览器操作、真实账号和数据库核对写入及回读，涉及两名私聊参与者和第三名转发收件人。默认矩阵在启动前核对八项新增 JavaScript 方法与实际 WASM 函数。

预检和调度先复现遗漏，再通过隔离夹具验证。冻结 WASM 仍缺少相关导出，完整网页用例等待新版 WASM。 [会话管理矩阵回执](../../openspec/changes/standalone-web-im/evidence/local-web-browser-message-operations.json)
