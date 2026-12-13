# Web IM 侧栏直接搜索联系人

侧栏输入过去只筛选已加载的会话。查找新联系人需要单独打开「新建会话」再输入同一关键词。

现在用户可以点击「搜索用户」或在结束输入法组字后按 Enter，使用原查询打开联系人搜索。查询和结果选择继续使用当前账号的公开用户接口，选择后重新核对联系人身份。取消会保留原筛选，成功进入会话后会清除筛选。

修复前，测试分别因找不到侧栏搜索按钮和按 Enter 后找不到对话框失败。修复后，测试同时验证 StrictMode 下只提交一次查询、输入法组字期间保持静默以及取消保留输入。真实 Chromium 和 Playwright WebKit 进一步覆盖用户名、昵称、原设备登录、网页静态版本切换和真实已读。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-sidebar-search-release-switch.json)
