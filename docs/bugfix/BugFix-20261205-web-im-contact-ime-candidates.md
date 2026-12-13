# 联系人搜索在确认输入法候选字时提前打开

接受候选字时，浏览器可能先通知组字结束，再投递 `isComposing: false`、`keyCode: 229` 的键盘事件。侧栏会将该 Enter 用于打开用户搜索。搜索弹窗也会让该 Enter 执行表单的默认提交，方向键会把焦点移出输入框。

侧栏、联系人搜索和群成员搜索都检查组字状态、事件的 `isComposing` 和候选键码。保留候选处理期间的输入焦点，普通 Enter 和方向键继续提交查询和在结果之间导航。

回归用例修复前收到意外打开的 `dialog`。Chromium 和 Playwright WebKit 在真实 Auth、Wire2 和隔离 PostgreSQL 上重放事件，随后正常选择同名联系人，收到真实消息和已读，并核对第三账号的访问拒绝。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-contact-ime-candidates.json)
