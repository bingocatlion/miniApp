# 输入法候选 Esc 会取消搜索弹窗

组字结束后，浏览器仍可能派发带输入法标记的候选 Esc。原生弹窗的取消处理仅检查组字状态，可能关闭弹窗并清除当前查询。

四种搜索弹窗通过已有按键判定拦截输入法 Esc，保留输入内容、焦点和聊天草稿。正常 Esc 沿用浏览器的搜索框与弹窗行为。

Chromium 先复现联系人弹窗允许候选键触发取消。修复后，两种浏览器使用组字及候选键事件核对四种弹窗，使用真实普通 Escape 核对关闭按钮的键盘行为。 [回执](../../openspec/changes/standalone-web-im/evidence/local-web-search-ime-escape.json)
