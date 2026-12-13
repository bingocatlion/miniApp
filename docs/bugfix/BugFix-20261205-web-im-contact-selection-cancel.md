# Web IM 等待联系人核验时可以取消

选择联系人后，弹窗曾禁用取消按钮并阻拦 Escape。网关响应慢时，用户困在弹窗内。解除禁用后，Playwright WebKit 还复现了从「新建会话」按钮打开时的焦点恢复问题。

每次选择将独立的中止信号传给会话服务。按 Escape、点击「取消」或卸载弹窗会撤回这次打开请求。会话服务在资料和历史读取完成后检查该信号，再决定是否提交新会话。弹窗关闭后焦点回到原入口，原会话、筛选和草稿保留。

验收暂扣真实 Wire2 网关回包，在取消后交还浏览器。Chromium 与 Playwright WebKit 验证两种取消方式、原会话的已读和草稿，以及重新选择时正常打开联系人。 [联系人取消回执](../../openspec/changes/standalone-web-im/evidence/local-web-contact-selection-cancel.json)
