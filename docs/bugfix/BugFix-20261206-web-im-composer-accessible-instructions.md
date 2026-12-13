# 输入和编辑框的快捷键说明

普通输入框和编辑框都能获得焦点，但浏览器读取的可访问描述为空。普通输入框的视觉提示还承担发送状态，消息进入待发时快捷键从原位置消失。

两种输入框各通过 `aria-describedby` 引用本身的快捷键说明。普通输入的礼貌播报区域只显示当前会话的发送状态。延迟提交时，同一状态元素保留到终态，快捷键描述在期间仍可读取。编辑器提供保存、换行、取消的说明。

Chromium 的浏览器无障碍树核对普通输入的描述。Chromium 和 Playwright WebKit 验证切换会话时发送状态按来源隔离，普通草稿在编辑取消及保存后保留。实际读屏发声继续验收。 [本地回执](../../openspec/changes/standalone-web-im/evidence/local-web-composer-accessible-instructions.json)
