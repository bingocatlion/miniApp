# 群成员操作确认的键盘焦点

进入邀请或移除确认后，原邀请结果被卸载，原成员操作按钮被禁用。确认区域没有承接键盘焦点，Esc 会关闭整个群成员面板。

确认打开时聚焦「取消」，两个按钮都关联当前的操作和目标。Esc 或取消会留在群成员面板，并聚焦原成员操作或保存原筛选词的邀请框。Tab 可以到达「确认操作」。提交后焦点留在面板的关闭按钮，状态和成员名单仍按服务端回执更新。

Chromium 复现确认区域无焦点。Playwright WebKit 补测发现默认 Tab 顺序跳过确认按钮，显式设置 `tabIndex` 后两个引擎通过。受控 SDK 用例还检查权限变化、同名邀请和提交次数。 [群确认键盘回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-confirmation-focus.json)
